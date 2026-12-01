//! [`Info`]: the most basic Ethereum JSON-RPC client, a node's tip and
//! chain ID; the full [`crate::Client`] extends it.

use std::sync::Arc;

use ::rpc::{Answer, Batch, RawJson, Request};
use alloy_primitives::U64;
use base::{InfoClient, NodeInfo};
use error::Context as _;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// An Ethereum node, read for its tip and chain ID.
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

/// The tip is `eth_blockNumber`; the chain is `eth_chainId`.
#[async_trait::async_trait]
impl InfoClient for Info {
    fn new(transport: Arc<dyn ::rpc::Client>) -> Self {
        Self { transport }
    }

    async fn tip(&self) -> error::Result<u64> {
        let tip: U64 = self.call("eth_blockNumber", json!([])).await?;
        Ok(tip.to())
    }

    async fn info(&self) -> error::Result<NodeInfo> {
        let chain_id: U64 = self.call("eth_chainId", json!([])).await?;
        Ok(NodeInfo {
            chain_id: chain_id.to_string(),
            tip: self.tip().await?,
        })
    }
}

/// A call's result decoded as `T`; an error keeps its [`::rpc::Error`].
pub(crate) fn decode<T: DeserializeOwned>(
    method: &str,
    reply: Result<RawJson, ::rpc::Error>,
) -> error::Result<T> {
    let raw = reply.with_context(|| format!("Ethereum {method}"))?;
    raw.deserialize()
        .with_context(|| format!("Ethereum {method} result"))
}
