//! The markets over the `market` and `market_candle_1h` models: each one
//! with its last quote, turning its feed on or off, its hourly candles of
//! an asset.

use dsql::Conn;

use error::Error;

use crate::{
    models::{
        market::{self, Quoted},
        market_candle_1h::{self, MarketCandles1h},
    },
    usecase::now,
};

/// How far back candles are read, Unix seconds.
const WEEK_S: i64 = 7 * 24 * 60 * 60;

/// Every market, by name, each with its last quote.
///
/// # Errors
///
/// The read.
pub(crate) async fn list(conn: &mut Conn) -> Result<Vec<Quoted>, Error> {
    let quoted = dsql::read(conn, async |tx| {
        let markets = market::db::find_all(tx).await?;
        let mut quoted = Vec::with_capacity(markets.len());
        for market in markets {
            let last_at = market_candle_1h::db::find_last_at(tx, &market.name).await?;
            quoted.push(Quoted { market, last_at });
        }
        Ok::<_, error::Error>(quoted)
    });
    quoted.await
}

/// Turns market `name`'s feed on (`feed`) or off; the market job reads it
/// on its next tick. Logged as `market.feed.set` (`market feed`, info).
///
/// # Errors
///
/// Not found for no such market; the write.
pub(crate) async fn set_feed(conn: &mut Conn, name: &str, feed: bool) -> Result<Quoted, Error> {
    let quoted = dsql::begin(conn, async |tx| {
        if market::db::set_feed(tx, name, feed, now()).await? == 0 {
            return Ok::<_, error::Error>(None);
        }
        let market = market::db::find(tx, name).await?;
        let last_at = market_candle_1h::db::find_last_at(tx, name).await?;
        Ok(market.map(|market| Quoted { market, last_at }))
    })
    .await?;
    let quoted = quoted.ok_or_else(|| Error::not_found("no such market"))?;
    tracing::info!(target: crate::events::MARKET_FEED_SET, market = name, feed);
    Ok(quoted)
}

/// Market `name`'s candles of `asset` from hour `after` (Unix seconds) on,
/// at most the last 7 days, oldest first.
///
/// # Errors
///
/// Not found for no such market; the read.
pub(crate) async fn candles(
    conn: &mut Conn,
    name: &str,
    asset: &str,
    after: Option<i64>,
) -> Result<MarketCandles1h, Error> {
    let from = after.unwrap_or(0).max(now() / 1000 - WEEK_S);
    let candles = dsql::read(conn, async |tx| {
        if market::db::find(tx, name).await?.is_none() {
            return Ok::<_, error::Error>(None);
        }
        let candles = market_candle_1h::db::find_of_market(tx, name, asset, from).await?;
        Ok(Some(candles))
    })
    .await?;
    candles.ok_or_else(|| Error::not_found("no such market"))
}
