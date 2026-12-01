//! The `trigger` package's [`Store`] over SQLite: a network's wallet indexes
//! at its confirmed block, every read inside the caller's one transaction,
//! every statement `wallet_index`'s.

use ::trigger::{
    Store,
    selection::{Index, Selector},
};
use base::{Address, Asset, Future, Network};
use dsql::Conn;

use crate::models::wallet_index;

/// [`Store`] over one read transaction of `network` at its confirmed
/// position.
pub(crate) struct Sqlite<'c> {
    conn: &'c mut Conn,
    network: Network,
    confirmed: i64,
}

impl<'c> Sqlite<'c> {
    /// `network`'s indexes over `conn`, read at `confirmed`.
    pub(crate) const fn new(conn: &'c mut Conn, network: Network, confirmed: i64) -> Self {
        Self {
            conn,
            network,
            confirmed,
        }
    }
}

impl Store for Sqlite<'_> {
    fn select<'a>(&'a mut self, selector: &'a Selector) -> Future<'a, ::error::Result<Vec<Index>>> {
        Box::pin(async move {
            let selected =
                wallet_index::db::select(self.conn, &self.network, selector, self.confirmed);
            selected.await
        })
    }

    fn find<'a>(
        &'a mut self,
        wanted: &'a [(Address, Asset)],
    ) -> Future<'a, ::error::Result<Vec<Index>>> {
        Box::pin(async move {
            let found = wallet_index::db::find(self.conn, &self.network, wanted, self.confirmed);
            found.await
        })
    }
}
