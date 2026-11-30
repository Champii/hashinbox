//! What differs per backend, picked when building: a value ([`choose`]) or
//! whole items ([`sqlite!`](crate::sqlite) and [`pg!`](crate::pg)).

use diesel_async::SimpleAsyncConnection as _;

use crate::Conn;

/// The value of the backend built: SQL text that differs, such as
/// `?1` against `$1`.
#[cfg(feature = "sqlite")]
pub fn choose<T>(sqlite: T, _pg: T) -> T {
    sqlite
}

/// The value of the backend built: SQL text that differs, such as
/// `?1` against `$1`.
#[cfg(feature = "pg")]
pub fn choose<T>(_sqlite: T, pg: T) -> T {
    pg
}

/// Runs `sql`, statements separated by `;`, with no result: a schema.
///
/// # Errors
///
/// When a statement fails.
pub async fn batch(conn: &mut Conn, sql: &str) -> diesel::QueryResult<()> {
    conn.batch_execute(sql).await
}

/// Its items or statements when built for SQLite, nothing otherwise: one of
/// a pair of functions with the same name, the other in [`pg!`](crate::pg).
#[cfg(feature = "sqlite")]
#[macro_export]
macro_rules! sqlite {
    ($($tokens:tt)*) => { $($tokens)* };
}

/// Its items or statements when built for SQLite, nothing otherwise: one of
/// a pair of functions with the same name, the other in [`pg!`](crate::pg).
#[cfg(not(feature = "sqlite"))]
#[macro_export]
macro_rules! sqlite {
    ($($tokens:tt)*) => {};
}

/// Its items or statements when built for Postgres, nothing otherwise: the
/// pair of [`sqlite!`](crate::sqlite).
#[cfg(feature = "pg")]
#[macro_export]
macro_rules! pg {
    ($($tokens:tt)*) => { $($tokens)* };
}

/// Its items or statements when built for Postgres, nothing otherwise: the
/// pair of [`sqlite!`](crate::sqlite).
#[cfg(not(feature = "pg"))]
#[macro_export]
macro_rules! pg {
    ($($tokens:tt)*) => {};
}
