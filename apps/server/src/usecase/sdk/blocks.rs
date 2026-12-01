//! `base::BlockStore` on the `block`, `wallet_index`, `transaction_index`
//! and `leg` models.

use base::{BlockHeader, BlockStore, Blocks, Future, Kept, Network};

use super::Stores;
use crate::models::{block, int};
use crate::usecase::blocks;

impl BlockStore for Stores {
    /// One write ([`blocks::keep`]); once it commits, each block is logged
    /// as `index.block.unmatched` (debug) or `index.block.matched` (info)
    /// (`position transactions matched legs`), each leg kept as `index.leg`
    /// (`wallet asset kind amount txid position total`, info), and each
    /// watched transaction found as `index.found` (`txid position
    /// reverted`, info).
    fn insert<'a>(&'a self, blocks: &'a Blocks) -> Future<'a, ::error::Result<Kept>> {
        Box::pin(async move {
            let mut conn = self.db.conn().await?;
            let kept = dsql::begin(&mut conn, async |tx| {
                blocks::keep(tx, blocks, &self.candles).await
            })
            .await?;
            let mut summary = Kept::default();
            for block in &kept {
                let (position, transactions, matched) =
                    (block.position, block.transactions, block.matched);
                let legs = block.legs.len();
                if matched > 0 {
                    tracing::info!(target: crate::events::INDEX_BLOCK_MATCHED, position, transactions, matched, legs);
                } else {
                    tracing::debug!(target: crate::events::INDEX_BLOCK_UNMATCHED, position, transactions, matched, legs);
                }
                for leg in block.legs.iter() {
                    let txid = leg.transaction.as_ref().map_or("-", |id| id.txid.as_str());
                    let total = leg.total.as_deref().unwrap_or("-");
                    tracing::info!(
                        target: crate::events::INDEX_LEG,
                        wallet = %leg.address, asset = %leg.asset, kind = leg.kind_name(),
                        amount = %leg.amount, txid, position, total
                    );
                }
                for (txid, reverted) in &block.found {
                    let (txid, reverted) = (txid.as_str(), *reverted);
                    tracing::info!(target: crate::events::INDEX_FOUND, txid, position, reverted);
                }
                summary.matched += matched as u64;
                summary.legs += legs as u64;
            }
            Ok(summary)
        })
    }

    fn find_last<'a>(
        &'a self,
        network: &'a Network,
    ) -> Future<'a, ::error::Result<Option<BlockHeader>>> {
        Box::pin(async move {
            dsql::with_conn(&self.db, async |c| {
                block::db::find_below(c, network, i64::MAX).await
            })
            .await?
            .map(|block| BlockHeader::try_from(&block))
            .transpose()
        })
    }

    fn delete<'a>(&'a self, network: &'a Network, from: u64) -> Future<'a, ::error::Result<()>> {
        Box::pin(async move {
            let from = int(from)?;
            let mut conn = self.db.conn().await?;
            dsql::begin(&mut conn, async |tx| {
                blocks::delete_from(tx, network, from).await
            })
            .await
        })
    }
}
