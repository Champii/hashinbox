//! Error responses handed to a handler: the request's method, matched path
//! and status, with the [`Error`] the response carries.

use std::sync::Arc;

use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};
use error::Error;

use super::Middleware;

/// A request answered with an [`Error`].
#[derive(Debug)]
pub struct Failed<'a> {
    /// Its method.
    pub method: &'a str,
    /// Its matched route (`/wallets/{id}`), else its path.
    pub path: &'a str,
    /// The response's status.
    pub status: u16,
    /// The error the response carries.
    pub error: &'a Error,
}

/// Calls its handler with every response carrying an `Arc<Error>` (as
/// `error`'s axum answer does); others pass untouched.
#[derive(Clone)]
pub struct ErrorsMiddleware {
    handle: fn(&Failed<'_>),
}

impl ErrorsMiddleware {
    /// Each failed request handed to `handle`.
    #[must_use]
    pub const fn new(handle: fn(&Failed<'_>)) -> Self {
        Self { handle }
    }
}

impl Middleware for ErrorsMiddleware {
    type Output = Response;

    async fn run(self, request: Request, next: Next) -> Response {
        let method = request.method().to_string();
        let path = request.extensions().get::<MatchedPath>().map_or_else(
            || request.uri().path().to_owned(),
            |matched| matched.as_str().to_owned(),
        );
        let response = next.run(request).await;
        if let Some(error) = response.extensions().get::<Arc<Error>>() {
            let status = response.status().as_u16();
            (self.handle)(&Failed {
                method: &method,
                path: &path,
                status,
                error,
            });
        }
        response
    }
}
