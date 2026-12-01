//! A login's session renewed: the `X-Session` response header.

use axum::{
    extract::Request,
    http::{HeaderName, HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
};

use httpio::middleware::{Middleware, Parsed};

use super::{AuthMiddleware, SessionJwt};
use crate::{
    models::{
        Client, Session,
        session::{Amr, Claimed, Claims},
    },
    usecase::{self, sessions},
};

/// The response header carrying a renewed session's JWT.
const X_SESSION: HeaderName = HeaderName::from_static("x-session");

/// Renews a password or passphrase login's session past half its
/// lifetime (issued again for its length, id, scopes and `amr` as its JWT
/// says; no absolute limit: a session in use slides on): the response,
/// unless a 401, carries the new JWT as `X-Session`. It is issued before
/// the handler runs, so a logout everywhere the handler does ends it too.
/// No session, no JWT, or one not due, passes.
#[derive(Clone, Copy)]
pub(crate) struct RenewalMiddleware;

impl Middleware for RenewalMiddleware {
    type Output = Response;

    async fn run(self, request: Request, next: Next) -> Response {
        let now = usecase::now().div_euclid(1000);
        let found = AuthMiddleware::get(&request).zip(SessionJwt::get(&request));
        let renewed = found.and_then(|(session, parsed)| renew(session, parsed, now));
        let mut response = next.run(request).await;
        let renewed = renewed.and_then(|token| HeaderValue::from_str(&token).ok());
        if let Some(value) = renewed
            && response.status() != StatusCode::UNAUTHORIZED
        {
            response.headers_mut().insert(X_SESSION, value);
        }
        response
    }
}

/// The JWT of `session` (`parsed`, its scopes as signed) issued
/// again at `now` (Unix seconds), when it is a user's login past half its
/// lifetime.
fn renew(session: &Session, parsed: &Parsed<Claims>, now: i64) -> Option<String> {
    let claims = Claimed::parse(parsed)?;
    let login = claims
        .amr
        .iter()
        .any(|amr| matches!(amr, Amr::Pwd | Amr::Passphrase));
    let ttl = claims.expires_at - claims.issued_at;
    let past_half = 2 * (now - claims.issued_at) > ttl;
    let due = matches!(claims.client, Client::User(_)) && login && past_half;
    due.then(|| {
        let (user, scopes, amr) = (&session.user, claims.scopes, claims.amr);
        sessions::issue(user, claims.id, scopes, ttl, amr, now).0
    })
}
