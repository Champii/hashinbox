//! [`Balances`]: what an address holds of an asset at a final block, read
//! from the chain itself.

use crate::{Address, Asset, Decimal, Networked};

/// One asset of one address at a final block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holding {
    /// The final block it is read at.
    pub position: u64,
    /// Atomic amount.
    pub amount: Decimal,
}

/// A chain that can read a balance at a final block: optional, a
/// [`Service`](crate::Service) may lack it.
#[async_trait::async_trait]
pub trait Balances: Networked + Send + Sync {
    /// The balance at a final block at or above `at`, with that block's
    /// position. `None`: the chain has not finalized `at` yet.
    ///
    /// # Errors
    ///
    /// When the node cannot answer, or `asset` is not one the chain reads.
    async fn balance(
        &self,
        address: &Address,
        asset: &Asset,
        at: u64,
    ) -> error::Result<Option<Holding>>;
}
