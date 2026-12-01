//! `TransactionIndexStore` on the `transaction_index` model. Giving one up
//! forgets its transaction ([`indexes::forget`]); the sends in flight
//! are the `transaction` model's pending rows.

use base::{
    Address, Confirmed, Future, IndexState, IntoIndex, Network, Networked as _, TransactionIndex,
    TransactionIndexStore,
};

use super::Stores;

use crate::models::{
    transaction::{self, Transaction, TransactionId},
    transaction_index::{self, Why},
};
use crate::usecase::indexes::transaction as indexes;

/// Index `index`'s id: its transaction's.
fn id(index: &TransactionIndex) -> error::Result<TransactionId> {
    Ok(TransactionId::new(index.network(), &index.transaction.id)?)
}

impl TransactionIndexStore for Stores {
    /// The index first (the chain's reads), then its write.
    fn insert<'a>(
        &'a self,
        index: &'a dyn IntoIndex<TransactionIndex>,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let index = index.index().await?;
            dsql::with_conn(&self.db, async |c| {
                transaction_index::db::insert(c, &index).await
            })
            .await
        })
    }

    fn find_all<'a>(
        &'a self,
        network: &'a Network,
    ) -> Future<'a, ::error::Result<Vec<TransactionIndex>>> {
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                transaction_index::db::find_all(c, network).await
            })
            .await
        })
    }

    fn move_start<'a>(
        &'a self,
        index: &'a TransactionIndex,
        start: u64,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let id = id(index)?;
            dsql::with_conn(&self.db, async |c| {
                transaction_index::db::move_start(c, &id, start).await
            })
            .await
        })
    }

    fn set_state<'a>(
        &'a self,
        index: &'a TransactionIndex,
        state: IndexState,
        reason: Option<&'a str>,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let id = id(index)?;
            dsql::with_conn(&self.db, async |c| {
                transaction_index::db::set_state(c, &id, state, reason).await
            })
            .await?;
            Ok(())
        })
    }

    /// One write, no block kept.
    fn settle<'a>(
        &'a self,
        index: &'a TransactionIndex,
        confirmed: &'a Confirmed,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let id = id(index)?;
            let mut conn = self.db.conn().await?;
            dsql::begin(&mut conn, async |tx| {
                // Found: its outcome on its transaction row, as a block
                // read would leave it.
                if let Some(found) = confirmed.found {
                    transaction::db::set_mined(tx, &id, found, confirmed.reverted).await?;
                }
                transaction_index::db::settle(tx, &id, confirmed).await
            })
            .await
        })
    }

    /// One write: `no_data`, and its transaction forgotten while pending
    /// (`jump`).
    fn give_up<'a>(&'a self, index: &'a TransactionIndex) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let id = id(index)?;
            let mut conn = self.db.conn().await?;
            dsql::begin(&mut conn, async |tx| {
                // Given up whether or not its transaction is pending.
                transaction_index::db::give_up(tx, &[&id], Why::Jump.as_str()).await?;
                indexes::forget(tx, &[&id], Why::Jump).await?;
                Ok::<_, error::Error>(())
            })
            .await
        })
    }

    fn delete<'a>(&'a self, index: &'a TransactionIndex) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let id = id(index)?;
            dsql::with_conn(&self.db, async |c| {
                transaction_index::db::delete(c, &id).await
            })
            .await?;
            Ok(())
        })
    }

    fn find_sent<'a>(
        &'a self,
        sender: &'a Address,
    ) -> Future<'a, ::error::Result<Vec<base::Transaction>>> {
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                transaction::db::find_sent_by(c, sender).await
            })
            .await?
            .into_iter()
            .map(Transaction::transaction)
            .collect::<error::Result<_>>()
        })
    }
}
