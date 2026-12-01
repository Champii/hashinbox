//! Universal axum pieces, no application types:
//!
//! - [`middleware`]: one job each (the request's bearer token, error
//!   handling, a verified JWT);
//! - [`Mount`]: embedded files and single-page apps;
//! - [`sse`]: event streams in short-lived responses that reconnect.

mod files;
pub mod middleware;
pub mod sse;

pub use files::{Cache, Embedded, Mount, Root};
