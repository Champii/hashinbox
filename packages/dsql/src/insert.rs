//! [`InsertAll`]: many rows in one go, on every backend. Plain
//! `.values(&rows)` does not compile on SQLite through diesel-async; a loop
//! of single inserts does, but pays one round trip per row. Use this.

use std::future::Future;

use diesel::{Insertable, QueryResult, Table, query_builder::InsertStatement};

use crate::Conn;

/// The statement `rows` make for `table`.
type Statement<T, R> = InsertStatement<T, <Vec<R> as Insertable<T>>::Values>;

/// Inserts many rows into a table: `leg::table.insert_all(tx, rows)`.
#[cfg(feature = "sqlite")]
pub trait InsertAll: Table + Sized {
    /// Inserts `rows`, owned, in one hop to SQLite's blocking pool, the way
    /// sync diesel inserts many rows; how many it inserted. No rows: none,
    /// nothing asked.
    fn insert_all<R>(
        self,
        conn: &mut Conn,
        rows: Vec<R>,
    ) -> impl Future<Output = QueryResult<usize>> + Send
    where
        Self: Send + 'static,
        R: Send + 'static,
        Vec<R>: Insertable<Self>,
        Statement<Self, R>: diesel::query_dsl::methods::ExecuteDsl<crate::Raw>;
}

#[cfg(feature = "sqlite")]
impl<T: Table> InsertAll for T {
    fn insert_all<R>(
        self,
        conn: &mut Conn,
        rows: Vec<R>,
    ) -> impl Future<Output = QueryResult<usize>> + Send
    where
        Self: Send + 'static,
        R: Send + 'static,
        Vec<R>: Insertable<Self>,
        Statement<Self, R>: diesel::query_dsl::methods::ExecuteDsl<crate::Raw>,
    {
        let insert = (!rows.is_empty()).then(|| {
            conn.spawn_blocking(move |raw| {
                diesel::RunQueryDsl::execute(diesel::insert_into(self).values(rows), raw)
            })
        });
        async move {
            match insert {
                Some(insert) => insert.await,
                None => Ok(0),
            }
        }
    }
}

/// Inserts many rows into a table: `leg::table.insert_all(tx, rows)`.
#[cfg(feature = "pg")]
pub trait InsertAll: Table + Sized {
    /// Inserts `rows` in one multi-row statement; how many it inserted. No
    /// rows: none, nothing asked.
    fn insert_all<R>(
        self,
        conn: &mut Conn,
        rows: Vec<R>,
    ) -> impl Future<Output = QueryResult<usize>> + Send
    where
        Self: Send,
        R: Send,
        Vec<R>: Insertable<Self>,
        Statement<Self, R>: diesel_async::methods::ExecuteDsl<Conn> + Send;
}

#[cfg(feature = "pg")]
impl<T: Table> InsertAll for T {
    async fn insert_all<R>(self, conn: &mut Conn, rows: Vec<R>) -> QueryResult<usize>
    where
        Self: Send,
        R: Send,
        Vec<R>: Insertable<Self>,
        Statement<Self, R>: diesel_async::methods::ExecuteDsl<Conn> + Send,
    {
        if rows.is_empty() {
            return Ok(0);
        }
        let statement = diesel::insert_into(self).values(rows);
        diesel_async::RunQueryDsl::execute(statement, conn).await
    }
}
