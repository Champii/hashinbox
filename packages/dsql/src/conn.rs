//! The backend's connection and the pool lending it.

#[cfg(feature = "sqlite")]
use std::{sync::Arc, time::Duration};

use diesel_async::pooled_connection::{
    AsyncDieselConnectionManager, ManagerConfig, RecyclingMethod, deadpool,
};

/// A connection of the backend built: SQLite behind diesel-async's
/// blocking wrapper (each query on Tokio's blocking pool).
#[cfg(feature = "sqlite")]
pub type Conn =
    diesel_async::sync_connection_wrapper::SyncConnectionWrapper<diesel::SqliteConnection>;

/// A connection of the backend built: Postgres, natively async.
#[cfg(feature = "pg")]
pub type Conn = diesel_async::AsyncPgConnection;

/// The backend built, for `ToSql`/`FromSql` written once.
pub type Backend = <Conn as diesel_async::AsyncConnectionCore>::Backend;

/// SQLite's own synchronous connection, as [`OnConnect`] sees it.
#[cfg(feature = "sqlite")]
pub type Raw = diesel::SqliteConnection;

/// Runs on each new SQLite connection before it is lent: SQL functions
/// written in Rust, pragmas of the application's own.
#[cfg(feature = "sqlite")]
pub type OnConnect = Arc<dyn Fn(&mut Raw) -> diesel::QueryResult<()> + Send + Sync>;

/// A lent connection; `&mut pooled` is a `&mut Conn`. Dropped, it goes back
/// to the pool, unless a transaction was left open in it: then it is closed,
/// and the backend rolls that transaction back.
pub type Pooled = deadpool::Object<Conn>;

/// How [`Pool::open`] opens the database.
pub struct Config {
    /// The database: a SQLite file path, or a Postgres URL.
    pub url: String,
    /// Connections open at most.
    pub max_size: usize,
    /// SQLite: how long a statement waits for another connection's lock.
    #[cfg(feature = "sqlite")]
    pub busy_timeout: Duration,
    /// SQLite: run on each new connection, after the built-in pragmas.
    #[cfg(feature = "sqlite")]
    pub on_connect: Option<OnConnect>,
}

impl Config {
    /// `url`, at most 4 connections; SQLite waits 5 s for a lock and runs
    /// nothing of the application's own on connect.
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            max_size: 4,
            #[cfg(feature = "sqlite")]
            busy_timeout: Duration::from_secs(5),
            #[cfg(feature = "sqlite")]
            on_connect: None,
        }
    }
}

/// The pool: connections opened as they are asked for, up to
/// [`Config::max_size`]. Clones share it.
#[derive(Clone)]
pub struct Pool(deadpool::Pool<Conn>);

impl Pool {
    /// The pool of `config`; opens no connection yet. Each SQLite connection
    /// runs `busy_timeout`, `journal_mode = WAL` and `foreign_keys = ON`,
    /// has `SUM_DECIMAL` (feature `decimal`), then runs
    /// [`Config::on_connect`].
    ///
    /// # Errors
    ///
    /// When the pool cannot be built.
    pub fn open(config: Config) -> anyhow::Result<Self> {
        let mut manager = ManagerConfig::<Conn>::default();
        // A lent connection is not pinged first: a broken one fails its query.
        manager.recycling_method = RecyclingMethod::Fast;
        #[cfg(feature = "sqlite")]
        {
            let (busy, hook) = (config.busy_timeout, config.on_connect.clone());
            manager.custom_setup =
                Box::new(move |url| Box::pin(sqlite::connect(url.to_owned(), busy, hook.clone())));
        }
        let manager = AsyncDieselConnectionManager::new_with_config(config.url, manager);
        let pool = deadpool::Pool::builder(manager)
            .max_size(config.max_size)
            .build()?;
        Ok(Self(pool))
    }

    /// A connection, opened if none is free.
    ///
    /// # Errors
    ///
    /// When a new connection does not open or set up.
    pub async fn conn(&self) -> anyhow::Result<Pooled> {
        Ok(self.0.get().await?)
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use std::time::Duration;

    use diesel::{
        Connection as _, ConnectionError, ConnectionResult, connection::SimpleConnection as _,
    };

    use super::{Conn, OnConnect, Raw};

    /// A SQLite connection to `url`, set up, on the blocking pool.
    pub(super) async fn connect(
        url: String,
        busy: Duration,
        hook: Option<OnConnect>,
    ) -> ConnectionResult<Conn> {
        let opened = tokio::task::spawn_blocking(move || {
            let mut raw = Raw::establish(&url)?;
            let pragmas = format!(
                "PRAGMA busy_timeout = {}; PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;",
                busy.as_millis()
            );
            raw.batch_execute(&pragmas)
                .map_err(ConnectionError::CouldntSetupConfiguration)?;
            #[cfg(feature = "decimal")]
            crate::decimal::register(&mut raw)
                .map_err(ConnectionError::CouldntSetupConfiguration)?;
            if let Some(hook) = hook {
                hook(&mut raw).map_err(ConnectionError::CouldntSetupConfiguration)?;
            }
            Ok(Conn::new(raw))
        });
        opened
            .await
            .map_err(|error| ConnectionError::BadConnection(error.to_string()))?
    }
}
