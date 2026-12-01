//! [`Info`]: the most basic Solana JSON-RPC client, a node's tip and
//! genesis hash; the full [`crate::Client`] extends it.

use std::sync::Arc;

use ::rpc::{Answer, Batch, RawJson, Request};
use base::{InfoClient, NodeInfo};
use error::Context as _;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Reads see blocks a supermajority voted on.
pub(crate) const CONFIRMED: &str = "confirmed";

/// A Solana node, read for its tip and genesis hash.
pub struct Info {
    transport: Arc<dyn ::rpc::Client>,
}

impl Info {
    /// One repeatable call, decoded.
    pub(crate) async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> error::Result<T> {
        let reply = self.transport.request(Request::new(method, params)).await;
        decode(method, reply)
    }
}

/// The node it reaches, as is.
#[async_trait::async_trait]
impl ::rpc::Client for Info {
    async fn request(&self, request: Request) -> Result<RawJson, ::rpc::Error> {
        self.transport.request(request).await
    }

    async fn batch(&self, batch: Batch) -> Result<Vec<Answer>, ::rpc::Error> {
        self.transport.batch(batch).await
    }

    async fn broadcast(&self, request: Request) -> Result<(), ::rpc::Error> {
        self.transport.broadcast(request).await
    }
}

/// The tip is `getSlot` at `confirmed`; the chain is `getGenesisHash`.
#[async_trait::async_trait]
impl InfoClient for Info {
    fn new(transport: Arc<dyn ::rpc::Client>) -> Self {
        Self { transport }
    }

    async fn tip(&self) -> error::Result<u64> {
        self.call("getSlot", json!([{ "commitment": CONFIRMED }]))
            .await
    }

    async fn info(&self) -> error::Result<NodeInfo> {
        let genesis: String = self.call("getGenesisHash", json!([])).await?;
        Ok(NodeInfo {
            chain_id: genesis,
            tip: self.tip().await?,
        })
    }
}

/// A call's result decoded as `T`, a call's or a batch entry's; an error
/// keeps its [`::rpc::Error`].
pub(crate) fn decode<T, E>(method: &str, reply: Result<RawJson, E>) -> error::Result<T>
where
    T: DeserializeOwned,
    E: Into<::rpc::Error>,
{
    let raw = reply
        .map_err(Into::<::rpc::Error>::into)
        .with_context(|| format!("Solana {method}"))?;
    raw.deserialize()
        .with_context(|| format!("Solana {method} result"))
}
