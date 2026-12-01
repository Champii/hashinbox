//! What an endpoint asks for, read from what the middleware found
//! (`api::middleware`): [`Session`] (401 when none), or an `Option` of it.

use axum::{
    extract::{FromRequestParts, OptionalFromRequestParts},
    http::request::Parts,
};

use error::Error;

use super::middleware::AuthMiddleware;
use crate::{models::Session, usecase::sessions::BEARER_REQUIRED};

/// The checked session; 401 when none.
impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Error> {
        let session = AuthMiddleware::get(parts).cloned();
        session.ok_or_else(|| Error::unauthenticated(BEARER_REQUIRED))
    }
}

/// The checked session, if a token was sent.
impl<S: Send + Sync> OptionalFromRequestParts<S> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Option<Self>, Error> {
        Ok(AuthMiddleware::get(parts).cloned())
    }
}
