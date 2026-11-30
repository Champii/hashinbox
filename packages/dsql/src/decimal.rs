//! Exact amounts (feature `decimal`): the column type is `decimal`'s own
//! ([`sql_types::Amount`], canonical text on SQLite, `NUMERIC` on
//! Postgres; its Rust value `decimal::Decimal`), as only it may give
//! `Decimal` its diesel traits. `dsql` adds [`sum_decimal`].
//!
//! SQL compares text as text: on SQLite, never `ORDER BY`, `<` or `SUM` a
//! decimal column in SQL; compare in Rust, add with [`sum_decimal`].

/// SQL types `dsql` brings.
pub mod sql_types {
    pub use decimal::sql::Amount;
}

diesel::define_sql_function! {
    /// The exact sum of `amount`, nulls skipped; `0` over no row. On SQLite
    /// every [`crate::Pool`] connection has it; a Postgres schema creates it
    /// from [`PG_SUM_DECIMAL`].
    #[aggregate]
    #[sql_name = "SUM_DECIMAL"]
    fn sum_decimal(amount: diesel::sql_types::Nullable<decimal::sql::Amount>) -> decimal::sql::Amount;
}

/// [`sum_decimal`] for a Postgres schema: `numeric` added, `0` over no row.
pub const PG_SUM_DECIMAL: &str = "CREATE AGGREGATE SUM_DECIMAL(numeric) \
     (SFUNC = numeric_add, STYPE = numeric, INITCOND = '0');";

/// [`sum_decimal`]'s running sum on SQLite.
#[cfg(feature = "sqlite")]
#[derive(Default)]
struct Sum(Option<decimal::Decimal>);

#[cfg(feature = "sqlite")]
impl diesel::sqlite::SqliteAggregateFunction<Option<decimal::Decimal>> for Sum {
    type Output = decimal::Decimal;

    fn step(&mut self, amount: Option<decimal::Decimal>) {
        let Some(amount) = amount else {
            return;
        };
        let sum = self.0.take().unwrap_or_else(decimal::Decimal::zero);
        self.0 = Some(decimal::Decimal::total([&sum, &amount]));
    }

    fn finalize(sum: Option<Self>) -> decimal::Decimal {
        sum.and_then(|sum| sum.0)
            .unwrap_or_else(decimal::Decimal::zero)
    }
}

/// Registers [`sum_decimal`] on a new SQLite connection. Diesel's own
/// `register_impl` is generated only for the SQL types it knows by name.
#[cfg(feature = "sqlite")]
pub(crate) fn register(raw: &mut crate::Raw) -> diesel::QueryResult<()> {
    use diesel::sql_types::Nullable;

    raw.register_aggregate_function::<
        Nullable<sql_types::Amount>,
        sql_types::Amount,
        Option<decimal::Decimal>,
        decimal::Decimal,
        Sum,
    >("SUM_DECIMAL")
}
