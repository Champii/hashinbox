//! Who is calling (design 096): one middleware on the whole router, and the
//! extractors reading what it found. It takes the bearer token
//! (`Authorization: Bearer …`, or `?token=` on a GET), checks it once
//! (`usecase::sessions::authenticate`) and puts the [`Caller`] in the
//! request. With no token it does nothing, and a handler's `Session` or
//! `Caller` answers 401; a bad one answers 401 at once, on any route.
//! Which scope a route needs is the route's (`scope::require!`, which
//! `#[scope::utoipa]` reads).

use std::sync::Arc;

use axum::{
    extract::{FromRequestParts, MatchedPath, OptionalFromRequestParts, Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header::AUTHORIZATION, request::Parts},
    middleware::Next,
    response::Response,
};

use error::{Error, ensure};

use crate::{
    api::AppState,
    auth, events,
    models::{Caller, Session},
    usecase::{self, sessions::bearer_required},
};

/// The response header carrying a renewed session's JWT.
const X_SESSION: HeaderName = HeaderName::from_static("x-session");

/// The middleware: the request's token checked, its [`Caller`] put in the
/// request, its session's scopes expanded once (`auth::DEPENDS`): what
/// every `require!` checks and `GET /v1/session` answers. A password or
/// passphrase login's session past half its lifetime is renewed
/// (`usecase::sessions::renewal`): the response, unless a 401, carries the
/// new JWT as `X-Session`. It is issued as of the request's start, so a
/// logout everywhere the handler does ends it too.
///
/// # Errors
///
/// 401 when a token is sent and refused; the store.
pub(crate) async fn authenticate(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Error> {
    let Some(token) = token_of(&request)? else {
        return Ok(next.run(request).await);
    };
    let at = usecase::now();
    // Its own connection, given back before the handler takes one.
    let mut caller = dsql::with_conn(&state.db, async |c| {
        usecase::sessions::authenticate(c, &token, at).await
    })
    .await?;
    let renewal = usecase::sessions::renewal(&caller.user, &caller.session, at.div_euclid(1000));
    caller.session.scopes = auth::expanded(&caller.session.scopes);
    request.extensions_mut().insert(caller);
    let mut response = next.run(request).await;
    let renewed = renewal.and_then(|issued| HeaderValue::from_str(&issued.token).ok());
    if let Some(value) = renewed
        && response.status() != StatusCode::UNAUTHORIZED
    {
        response.headers_mut().insert(X_SESSION, value);
    }
    Ok(response)
}

/// The outermost middleware: an unexpected failure (this server or a
/// dependency failed: a 5xx kind) logged once at warn
/// (`events::API_ERROR`) from the error it carries: its method, matched
/// path, status, kind, reason and cause chain. A client error is not
/// logged, but a request refused for want of a scope is logged
/// `events::AUTH_DENIED`.
pub(crate) async fn log_errors(request: Request, next: Next) -> Response {
    let method = request.method().to_string();
    let path = request.extensions().get::<MatchedPath>().map_or_else(
        || request.uri().path().to_owned(),
        |matched| matched.as_str().to_owned(),
    );
    let response = next.run(request).await;
    let Some(error) = response.extensions().get::<Arc<Error>>() else {
        return response;
    };
    if error.kind.http_status() >= 500 {
        let status = response.status().as_u16();
        let (kind, reason) = (error.kind.as_str(), error.reason.as_deref());
        let text = format!("{error:#}");
        tracing::warn!(target: events::API_ERROR, method, path, status, kind, reason, error = text);
    }
    if let Some(denied) = error.find::<scope::Denied>() {
        tracing::info!(target: events::AUTH_DENIED, scope = denied.needed());
    }
    response
}

/// The token `request` sends: its `Authorization: Bearer …`, or, on a GET
/// without one, its `?token=` (an `EventSource` sets no header).
///
/// # Errors
///
/// 401 when `Authorization` is not `Bearer …`.
fn token_of(request: &Request) -> Result<Option<String>, Error> {
    if let Some(header) = request.headers().get(AUTHORIZATION) {
        let header = header.to_str().map_err(|_| bearer_required())?;
        let (scheme, token) = header.split_once(' ').ok_or_else(bearer_required)?;
        ensure!(
            scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty(),
            bearer_required()
        );
        return Ok(Some(token.trim().to_owned()));
    }
    if request.method() != Method::GET {
        return Ok(None);
    }
    let query = request.uri().query().unwrap_or_default();
    let mut pairs = url::form_urlencoded::parse(query.as_bytes());
    Ok(pairs
        .find(|(name, _)| name == "token")
        .map(|(_, token)| token.into_owned()))
}

/// The checked caller; 401 when none.
impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Error> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(bearer_required)
    }
}

/// The checked caller, if a token was sent.
impl<S: Send + Sync> OptionalFromRequestParts<S> for Caller {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Option<Self>, Error> {
        Ok(parts.extensions.get::<Self>().cloned())
    }
}

/// The checked caller's session; 401 when none.
impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Error> {
        let caller = parts.extensions.get::<Caller>();
        let caller = caller.ok_or_else(bearer_required)?;
        Ok(caller.session.clone())
    }
}

/// The checked caller's session, if a token was sent.
impl<S: Send + Sync> OptionalFromRequestParts<S> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Option<Self>, Error> {
        let caller = parts.extensions.get::<Caller>();
        Ok(caller.map(|caller| caller.session.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::{Router, body::Body, middleware::from_fn, routing::get};
    use tower::ServiceExt as _;
    use tracing::instrument::WithSubscriber as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    /// The lines written, kept.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The lines `path` logs, asked through [`log_errors`].
    async fn logged(path: &str) -> Vec<String> {
        async fn missing() -> Result<(), Error> {
            Err(Error::not_found("no such wallet"))
        }
        async fn down() -> Result<(), Error> {
            Err(Error::unavailable("node down"))
        }
        async fn denied() -> Result<(), Error> {
            let needed: scope::Scope = "com.hashinbox.wallets:read".parse().unwrap();
            Err(scope::Denied::new(needed).into())
        }
        let router = Router::new()
            .route("/missing/{id}", get(missing))
            .route("/denied", get(denied))
            .route("/down/{id}", get(down))
            .layer(from_fn(log_errors));
        let written = Written::default();
        let into = written.clone();
        let layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(move || into.clone());
        let request = axum::http::Request::get(path).body(Body::empty()).unwrap();
        router
            .oneshot(request)
            .with_subscriber(tracing_subscriber::registry().with(layer))
            .await
            .unwrap();
        let text = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[tokio::test]
    async fn an_unexpected_failure_is_logged_once_with_its_kind() {
        let lines = logged("/down/w1").await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(events::API_ERROR), "{lines:?}");
        assert!(lines[0].contains("path=\"/down/{id}\""), "{lines:?}");
        assert!(
            lines[0].contains("status=503 kind=\"unavailable\""),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn a_client_error_is_not_logged() {
        let lines = logged("/missing/w1").await;
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[tokio::test]
    async fn a_denied_scope_is_logged_auth_denied_with_the_scope() {
        let lines = logged("/denied").await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(events::AUTH_DENIED), "{lines:?}");
        assert!(
            lines[0].contains("scope=\"com.hashinbox.wallets:read\""),
            "{lines:?}"
        );
    }
}
