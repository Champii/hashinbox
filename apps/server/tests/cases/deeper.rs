//! A reorg deeper than the confirmations takes back a send already final
//! (its job done); the chain mines it again on the new branch. The
//! sender's spend counts once: nothing stays pending, what it can spend is
//! what it holds.

use base::testing::{Caps, TestChain};

use super::{App, accepted, at_tip, funded, indexed, settle, succeeded, text, until};

pub(super) const NEEDS: Caps = Caps::REORG;

pub(super) fn prepare<T: TestChain>(_chain: &T) {}

pub(super) async fn case<T: TestChain>(app: &App, chain: &T) {
    let wallet = funded(app, chain).await;
    let payee = indexed(app, chain).await;
    let job = app
        .api
        .send(&wallet, "native", &payee.address, "0.25")
        .await;
    accepted(app, &job).await;
    let sent_at = chain.tip() + 1;
    settle(app, chain).await;
    succeeded(app, &job).await;
    at_tip(app, chain).await;

    // Back below the send's block; the send lands again in the first new
    // block, then the chain passes the old tip.
    let depth = chain.tip() - sent_at + 2;
    chain.reorg(depth, 0);
    chain.mine(depth + 3);
    at_tip(app, chain).await;
    until("one network index past the reorg", || async {
        let network = app.api.network().await;
        if network["index"]["reorgs"].as_u64() >= Some(1) {
            return Ok(());
        }
        Err(network.to_string())
    })
    .await;
    chain.mine(1);
    at_tip(app, chain).await;
    until("nothing held: spendable is what it holds", || async {
        let index = app.api.index_of(&wallet, "native").await;
        if text(&index, "balance_confirmed_spendable") == text(&index, "balance_confirmed")
            && text(&index, "balance_pending") == text(&index, "balance_confirmed")
        {
            return Ok(());
        }
        let legs = app.api.legs(&wallet, "native").await;
        Err(format!("{index} {legs:?}"))
    })
    .await;
}
