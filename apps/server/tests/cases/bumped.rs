//! A send no block takes (the mempool held) is bumped once it has missed
//! `bump_after` blocks: a replacement at its nonce, a fee up. Released,
//! the chain mines one version; the job is done, the spend counted once.

use base::testing::{Caps, TestChain};

use super::{App, accepted, at_tip, funded, indexed, settle, succeeded, until};

pub(super) const NEEDS: Caps = Caps::NONE;

/// Ethereum's default `bump_after`, and a few more.
const MISSED: u64 = 55;

pub(super) fn prepare<T: TestChain>(_chain: &T) {}

pub(super) async fn case<T: TestChain>(app: &App, chain: &T) {
    let wallet = funded(app, chain).await;
    let payee = indexed(app, chain).await;
    chain.hold(true);
    let job = app
        .api
        .send(&wallet, "native", &payee.address, "0.25")
        .await;
    accepted(app, &job).await;
    chain.mine(MISSED);
    at_tip(app, chain).await;
    let bumped = until("a bump", || async {
        let seen = app.api.job(&job).await;
        if seen["progress"]["bumps"].as_u64() >= Some(1) {
            return Ok(seen);
        }
        Err(seen.to_string())
    })
    .await;
    chain.hold(false);
    settle(app, chain).await;
    succeeded(app, &job).await;
    let legs = app.api.legs(&wallet, "native").await;
    let spent = legs.iter().filter(|leg| leg["kind"] == 1).count();
    assert_eq!(spent, 1, "{bumped} {legs:?}");
}
