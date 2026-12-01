//! Scripted answers: [`Held`] balances, [`Confirms`] verdicts, [`Holders`]
//! and [`TipInfo`], a node's tip.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use error::Context as _;
use serde_json::json;

use super::lock;
use crate::{
    Address, Asset, Balances, Confirmed, Confirmer, Decimal, Holding, Holdings, InfoClient,
    Network, Networked, NodeInfo, Spends, TransactionId,
};

/// What the chain says each address holds, by its text: a holding,
/// answered whatever final block was asked for, or `None` (not answerable
/// yet); a read of an address not set fails.
pub struct Held {
    network: Network,
    held: Mutex<BTreeMap<String, Option<Holding>>>,
}

impl Held {
    /// Balances of `network` that know of no address yet.
    #[must_use]
    pub fn new(network: Network) -> Self {
        Self {
            network,
            held: Mutex::default(),
        }
    }

    /// `address` holds `amount` at `position`; `None`: not answerable.
    pub fn set(&self, address: &str, held: Option<(u64, u64)>) {
        let held = held.map(|(position, amount)| Holding {
            position,
            amount: Decimal::from(amount),
        });
        lock(&self.held).insert(address.to_owned(), held);
    }
}

impl Networked for Held {
    fn network(&self) -> &Network {
        &self.network
    }
}

#[async_trait::async_trait]
impl Balances for Held {
    async fn balance(
        &self,
        address: &Address,
        _asset: &Asset,
        _at: u64,
    ) -> error::Result<Option<Holding>> {
        let held = lock(&self.held).get(&address.value).cloned();
        held.context("the node cannot read this balance")
    }
}

/// What the chain says of each transaction, by its txid: judged at a
/// block, found in one (reverted there or not) or not, or `None` (not
/// answerable yet); a read of a txid not set fails.
pub struct Confirms {
    network: Network,
    judged: Mutex<BTreeMap<String, Option<Confirmed>>>,
}

impl Confirms {
    /// A confirmer of `network` that knows of no transaction yet.
    #[must_use]
    pub fn new(network: Network) -> Self {
        Self {
            network,
            judged: Mutex::default(),
        }
    }

    /// `txid` is judged at `position`, `found` in a block or not, `reverted`
    /// there or not; `None`: not answerable.
    pub fn set(&self, txid: &str, judged: Option<(u64, Option<u64>, bool)>) {
        let judged = judged.map(|(position, found, reverted)| Confirmed {
            position,
            found,
            reverted,
        });
        lock(&self.judged).insert(txid.to_owned(), judged);
    }
}

impl Networked for Confirms {
    fn network(&self) -> &Network {
        &self.network
    }
}

#[async_trait::async_trait]
impl Confirmer for Confirms {
    async fn confirm(&self, id: &TransactionId, _at: u64) -> error::Result<Option<Confirmed>> {
        let judged = lock(&self.judged).get(&id.id).cloned();
        judged.context("the node cannot tell")
    }
}

/// [`Holdings`] where every recipient holds every asset ([`Holders::all`])
/// or only the addresses named ([`Holders::of`]), until told otherwise
/// ([`Holders::hold_as`]).
pub struct Holders(Mutex<Option<Vec<String>>>);

impl Holders {
    /// Every recipient holds every asset.
    #[must_use]
    pub const fn all() -> Self {
        Self(Mutex::new(None))
    }

    /// The addresses whose text is one of `addresses` hold every asset.
    #[must_use]
    pub fn of<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Self {
        let of = addresses.into_iter().map(str::to_owned).collect();
        Self(Mutex::new(Some(of)))
    }

    /// From now on, hold as `holders` does.
    pub fn hold_as(&self, holders: Self) {
        let holders = holders
            .0
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        *lock(&self.0) = holders;
    }
}

#[async_trait::async_trait]
impl Holdings for Holders {
    async fn holds(&self, spends: &Spends) -> error::Result<Vec<bool>> {
        let of = lock(&self.0).clone();
        let holds = |to: &Address| of.as_ref().is_none_or(|of| of.contains(&to.value));
        let held = spends
            .iter()
            .map(|spend| spend.to.as_ref().is_some_and(holds))
            .collect();
        Ok(held)
    }
}

/// Forwards every call of `rpc::Client` to the node `.0`.
macro_rules! forward {
    ($($info:ty),+) => {$(
        #[async_trait::async_trait]
        impl rpc::Client for $info {
            async fn request(
                &self,
                request: rpc::Request,
            ) -> Result<rpc::RawJson, rpc::Error>  {
                self.0.request(request).await
            }

            async fn batch(
                &self,
                batch: rpc::Batch,
            ) -> Result<Vec<rpc::Answer>, rpc::Error>  {
                self.0.batch(batch).await
            }

            async fn broadcast(
                &self,
                request: rpc::Request,
            ) -> Result<(), rpc::Error>  {
                self.0.broadcast(request).await
            }
        }
    )+};
}

forward!(TipInfo, Unasked);

/// An [`InfoClient`] over an rpc client: its tip is the node's `tip` call;
/// it tells no info.
pub struct TipInfo(Arc<dyn rpc::Client>);

/// An [`InfoClient`] that asks its node nothing: at tip 0, serving chain
/// [`Unasked::CHAIN_ID`]. Calls through it reach the node.
pub struct Unasked(Arc<dyn rpc::Client>);

impl Unasked {
    /// The chain it says its node serves.
    pub const CHAIN_ID: &str = "unasked";
}

#[async_trait::async_trait]
impl InfoClient for Unasked {
    fn new(node: Arc<dyn rpc::Client>) -> Self {
        Self(node)
    }

    async fn tip(&self) -> error::Result<u64> {
        Ok(0)
    }

    async fn info(&self) -> error::Result<NodeInfo> {
        let info = NodeInfo {
            chain_id: Self::CHAIN_ID.to_owned(),
            tip: 0,
        };
        Ok(info)
    }
}

#[async_trait::async_trait]
impl InfoClient for TipInfo {
    fn new(node: Arc<dyn rpc::Client>) -> Self {
        Self(node)
    }

    async fn tip(&self) -> error::Result<u64> {
        let raw = self.0.request(rpc::Request::new("tip", json!([]))).await?;
        Ok(raw.deserialize()?)
    }

    async fn info(&self) -> error::Result<NodeInfo> {
        Err(error::Error::unimplemented("TipInfo tells only its tip"))
    }
}
