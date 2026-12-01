//! A typed client of the hashinbox API. `client`, `error`, `middleware`,
//! `scope`, `session` and `secret` are hand-written; `models` and
//! `operations` are written by cligen (`apps/server/build.rs`).
//!
//! ```no_run
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use hashinbox_client::{HttpClient, Issue, Secret, middleware, operations::*};
//!
//! let secret = Secret::parse("hip/…", "his/…")?;
//! let session = secret.issue(Issue::new())?;
//! let client = HttpClient::new("https://pay.example.com").with(middleware::token(session.token));
//! let assets = assets_list(&client, AssetsListRequest).await?;
//! # Ok(()) }
//! ```

pub mod client;
pub mod error;
#[cfg(feature = "reqwest")]
pub mod middleware;
pub mod models;
pub mod operations;
pub mod scope;
pub mod secret;
pub mod session;

#[cfg(feature = "reqwest")]
pub use client::http::{Answer, HttpClient, Middleware, Retry, Sent};
pub use client::{Error, Operation};
pub use error::{ApiError, reason};
#[cfg(feature = "reqwest")]
pub use middleware::SessionStore;
pub use scope::{Packed, Scope, Scopes, fill};
pub use secret::{Issue, Secret};
pub use session::{Invalid, Session};
