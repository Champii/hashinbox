//! A market with when its last quote answered: a `market` row and its
//! newest candle (`market_candle_1h`), read in one query.

use diesel::{
    QueryableByName,
    sql_types::{BigInt, Bool, Nullable, Text},
};
use serde::Serialize;

/// A market and when its last quote answered.
#[derive(Clone, Debug, PartialEq, Eq, QueryableByName, Serialize, utoipa::ToSchema)]
#[schema(as = MarketListing)]
pub(crate) struct MarketQuote {
    /// Its implementation: `binance`, `kraken`, `coinbase`, `bitstamp` or
    /// `coingecko`.
    #[diesel(sql_type = Text)]
    pub(crate) name: String,
    /// Whether it is asked for quotes.
    #[diesel(sql_type = Bool)]
    pub(crate) feed: bool,
    /// Unix ms it was last changed.
    #[diesel(sql_type = BigInt)]
    pub(crate) updated_at: i64,
    /// When its last quote answered, Unix ms; always present, null: no
    /// candle kept.
    #[diesel(sql_type = Nullable<BigInt>)]
    #[schema(required)]
    pub(crate) last_at: Option<i64>,
}

/// The quote statements.
pub(crate) mod db {
    use diesel::{QueryResult, sql_types::Text};
    use dsql::{Conn, prelude::RunQueryDsl};

    use super::MarketQuote;

    /// A market's columns and its newest candle's `updated_at`.
    const SELECT: &str = "SELECT m.name, m.feed, m.updated_at, \
        (SELECT MAX(c.updated_at) FROM market_candle_1h c WHERE c.market = m.name) AS last_at \
        FROM market m";

    /// Every market, by name.
    pub(crate) async fn find_all(conn: &mut Conn) -> QueryResult<Vec<MarketQuote>> {
        diesel::sql_query(format!("{SELECT} ORDER BY m.name"))
            .load(conn)
            .await
    }

    /// Market `name`; not found unless kept.
    pub(crate) async fn get(conn: &mut Conn, name: &str) -> QueryResult<MarketQuote> {
        diesel::sql_query(format!("{SELECT} WHERE m.name = ?1"))
            .bind::<Text, _>(name)
            .get_result(conn)
            .await
    }
}
