//! `WalletIndexStore` on the `wallet_index` model; an index's wallet is kept
//! with it (watch-only when its key is not kept). A settle and a restart
//! write on the `leg`, `transaction` and `transaction_index` models too.

use base::{Future, Holding, IndexState, IntoIndex, Network, WalletIndex, WalletIndexStore};

use super::Stores;
use crate::models::{
    Leg, Wallet, int,
    leg::{self, Legs},
    transaction,
    transaction_index::Why,
    uint, wallet, wallet_index,
    wallet_index::WalletIndexId,
};
use crate::usecase::indexes::{transaction as transactions, wallet as wallets};

impl WalletIndexStore for Stores {
    /// The index first (the chain's reads), then one write: its wallet and
    /// the index.
    fn insert<'a>(
        &'a self,
        index: &'a dyn IntoIndex<WalletIndex>,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let index = index.index().await?;
            let mut conn = self.db.conn().await?;
            dsql::begin(&mut conn, async |tx| {
                wallet::db::insert(tx, &Wallet::from_address(&index.address)?).await?;
                wallet_index::db::insert(tx, &index).await
            })
            .await
        })
    }

    fn find_next<'a>(
        &'a self,
        network: &'a Network,
        from: u64,
        through: Option<u64>,
    ) -> Future<'a, ::error::Result<Option<u64>>> {
        Box::pin(async move {
            let from = int(from)?;
            // Above SQLite's range bounds nothing.
            let through = through.map(|through| int(through).unwrap_or(i64::MAX));
            dsql::with_conn(&self.db, async |c| {
                wallet_index::db::find_next(c, network, from, through).await
            })
            .await?
            .map(uint)
            .transpose()
        })
    }

    fn find_all<'a>(
        &'a self,
        network: &'a Network,
    ) -> Future<'a, ::error::Result<Vec<WalletIndex>>> {
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                wallet_index::db::find_all(c, network).await
            })
            .await
        })
    }

    fn find_behind<'a>(
        &'a self,
        network: &'a Network,
        below: u64,
        limit: usize,
    ) -> Future<'a, ::error::Result<Vec<WalletIndex>>> {
        // Above SQLite's range: every index is below it; take them all.
        let below = int(below).unwrap_or(i64::MAX);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                wallet_index::db::find_behind(c, network, below, limit).await
            })
            .await
        })
    }

    fn move_start<'a>(
        &'a self,
        index: &'a WalletIndex,
        start: u64,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                wallet_index::db::move_start(c, index, start).await
            })
            .await
        })
    }

    fn set_state<'a>(
        &'a self,
        index: &'a WalletIndex,
        state: IndexState,
        reason: Option<&'a str>,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let (address, asset) = (&index.address, Some(index.asset.id.as_str()));
            dsql::with_conn(&self.db, async |c| {
                wallet_index::db::set_state(c, address, asset, state, reason).await
            })
            .await?;
            Ok(())
        })
    }
    /// One write, no block kept: the adjustment at `S` (already kept:
    /// `false`; none when it would be zero), the index continuing from
    /// `S + 1`. Its pending sends stay: each one's transaction index settles
    /// itself. Once written, logged (`wallet asset position stored_total
    /// chain_balance adjustment`) as `index.settle.unchanged` (debug) or,
    /// when the balance was adjusted, `index.settle.adjusted` (warn).
    fn settle<'a>(
        &'a self,
        index: &'a WalletIndex,
        holding: &'a Holding,
    ) -> Future<'a, ::error::Result<bool>> {
        Box::pin(async move {
            let mut conn = self.db.conn().await?;
            let settled = dsql::begin(&mut conn, async |tx| {
                let id = WalletIndexId::of(&index.address, &index.asset)?;
                let position = int(holding.position)?;
                let stored = leg::db::find_total(tx, &id, position).await?;
                let amount = &holding.amount - &stored;
                if amount != base::Decimal::zero() {
                    let adjustment = Leg::adjustment(position, &id, 0, &amount)?;
                    if leg::db::is_kept(tx, &adjustment.id).await? {
                        return Ok::<_, error::Error>(None);
                    }
                    leg::db::append(tx, &mut Legs::from(vec![adjustment]), position).await?;
                }
                wallet_index::db::settle(tx, &id, position).await?;
                Ok(Some((stored, amount)))
            });
            let Some((stored_total, adjustment)) = settled.await? else {
                return Ok(false);
            };
            let (wallet, asset) = (index.address.value.as_str(), index.asset.id.as_str());
            let (position, chain_balance) = (holding.position, &holding.amount);
            if adjustment == base::Decimal::zero() {
                tracing::debug!(
                    target: crate::events::INDEX_SETTLE_UNCHANGED,
                    wallet, asset, position,
                    stored_total = %stored_total, chain_balance = %chain_balance, adjustment = %adjustment
                );
            } else {
                tracing::warn!(
                    target: crate::events::INDEX_SETTLE_ADJUSTED,
                    wallet, asset, position,
                    stored_total = %stored_total, chain_balance = %chain_balance, adjustment = %adjustment
                );
            }
            Ok(true)
        })
    }

    /// One write: the coins the index still shows unspent archived and
    /// written off ([`wallets::write_off`]), the index restarted, its pending sends
    /// forgotten (`jump`).
    fn restart<'a>(
        &'a self,
        index: &'a WalletIndex,
        birthday: u64,
    ) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let mut conn = self.db.conn().await?;
            dsql::begin(&mut conn, async |tx| {
                let id = WalletIndexId::of(&index.address, &index.asset)?;
                if let Some(at) = index.progress.indexed_at {
                    wallets::write_off(tx, &id, at, birthday).await?;
                }
                wallet_index::db::restart(tx, &id, birthday).await?;
                let sent = transaction::db::find_sent(tx, &id).await?;
                transactions::forget(tx, &sent, Why::Jump).await?;
                Ok::<_, error::Error>(())
            })
            .await
        })
    }
}
