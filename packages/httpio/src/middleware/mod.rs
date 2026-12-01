//! Middleware, one job each: a struct holding its configuration, applied
//! with [`Middleware::layer`], and, when it puts something in the request,
//! a `get` reading it back. [`BearerMiddleware`] passes a request without
//! a token and stops only a malformed one; [`JwtMiddleware`] parses it.

mod bearer;
mod errors;
pub mod jwt;

use std::{future::Future, pin::Pin};

use axum::{
    extract::{Request, State},
    http::{Extensions, request::Parts},
    middleware::{FromFnLayer, Next, from_fn_with_state},
    response::{IntoResponse, Response},
};

pub use bearer::BearerMiddleware;
pub use errors::{ErrorsMiddleware, Failed};
pub use jwt::{JwtMiddleware, Parsed, Rejected};

/// A middleware: its configuration, cloned for each request it runs on.
pub trait Middleware: Clone + Send + Sync + 'static {
    /// What [`Middleware::run`] answers.
    type Output: IntoResponse;

    /// Runs on `request`: answers itself, or `next`'s answer.
    fn run(self, request: Request, next: Next) -> impl Future<Output = Self::Output> + Send;

    /// The axum layer running it on every request of a router.
    fn layer(self) -> Layer<Self> {
        let run: Run<Self> = |State(middleware), request, next| {
            Box::pin(async move { middleware.run(request, next).await.into_response() })
        };
        from_fn_with_state(self, run)
    }
}

/// [`Middleware::run`] as `from_fn_with_state` takes it.
type Run<M> = fn(State<M>, Request, Next) -> Pin<Box<dyn Future<Output = Response> + Send>>;

/// The layer of a [`Middleware`] `M`: give it to `Router::layer`.
pub type Layer<M> = FromFnLayer<Run<M>, M, (State<M>, Request)>;

/// What a middleware's `get` reads from: a request, or its parts (an
/// extractor's).
pub trait HasExtensions {
    /// Its extensions.
    fn extensions(&self) -> &Extensions;
    /// Its extensions, to change.
    fn extensions_mut(&mut self) -> &mut Extensions;
}

impl HasExtensions for Request {
    fn extensions(&self) -> &Extensions {
        Self::extensions(self)
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        Self::extensions_mut(self)
    }
}

impl HasExtensions for Parts {
    fn extensions(&self) -> &Extensions {
        &self.extensions
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}
