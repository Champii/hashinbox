//! [`Chain`]: Tron blocks as `base` blocks, confirmed `confirmations` below
//! the tip.

use base::{Block, Blocks, Chained, Dated, Line, Network, Networked, Tips};

use crate::{Client, Tokens};

/// One Tron network read from its node. Position and height are both the
/// block number (Tron skips none); a block is confirmed once
/// `confirmations` below the tip (19, about where the solidified block
/// sits), and nothing more than `max_depth` below the tip is read. Legs are
/// of TRX and of the allowlisted tokens only.
pub struct Chain {
    rpc: Client,
    network: Network,
    tokens: Tokens,
    confirmations: u64,
    max_depth: Option<u64>,
}

impl Chain {
    /// Reads over `rpc`, indexing `tokens`, a block confirmed
    /// `confirmations` below the tip, nothing more than `max_depth` below
    /// it (`None`: no limit).
    #[must_use]
    pub fn new(rpc: Client, tokens: Tokens, confirmations: u64, max_depth: Option<u64>) -> Self {
        let network = rpc.network().into();
        Self {
            rpc,
            network,
            tokens,
            confirmations,
            max_depth,
        }
    }
}

impl Networked for Chain {
    fn network(&self) -> &Network {
        &self.network
    }
}

#[async_trait::async_trait]
impl Chained for Chain {
    async fn tips(&self) -> error::Result<Tips> {
        self.rpc.tips().await
    }

    fn confirmations(&self) -> u64 {
        self.confirmations
    }

    /// Tron skips no number: a block the node does not hold yet is an
    /// error, not `None`.
    async fn block(&self, position: u64) -> error::Result<Option<Block>> {
        let block = self.blocks(position, position).await?.first().cloned();
        error::ensure!(
            block.is_some(),
            OutOfRange,
            reason = "not_yet",
            "Tron block {position} is not available yet"
        );
        Ok(block)
    }

    async fn blocks(&self, start: u64, end: u64) -> error::Result<Blocks> {
        self.rpc
            .blocks(start, end, &self.tokens, self.confirmations)
            .await
    }

    /// The tip less `max_depth`; none set: no line. Tron reads no balance
    /// at a past block, so an index is never settled, only read.
    fn line(&self) -> Line {
        Line::Depth(self.max_depth.unwrap_or(u64::MAX))
    }
}

/// Finds blocks by time through header-only reads.
#[async_trait::async_trait]
impl Dated for Chain {
    async fn time(&self, position: u64) -> error::Result<Option<u64>> {
        Ok(Some(self.rpc.time(position).await?))
    }
}
