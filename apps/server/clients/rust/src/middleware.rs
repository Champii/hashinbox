//! Hand-written: sessions as [`HttpClient`](crate::HttpClient) middleware.
//! A [`SessionStore`] holds the session [`session`] sends:
//! `client.with(totp(store.clone())).with(session(store.clone())).with(renew(store))`;
//! a fixed token is `client.with(token(t))`. The caller puts the session
//! there: a login's (`store.set_session(Some(Session::parse(issued.token)?))`),
//! or one a key signs (`secret.issue(…)`).

use std::sync::{Arc, RwLock};

use reqwest::header::{AUTHORIZATION, HeaderValue};

use crate::client::http::{Answer, BoxFuture, Middleware, Retry, Sent};
use crate::client::{ApiError, reason};
use crate::models::Kind;
use crate::operations::SESSION_CREATE;
use crate::session::Session;

/// The headers the middleware read and send.
pub mod header {
    use reqwest::header::HeaderName;

    /// On an answer: the renewed session (a JWT) to send from now.
    pub const SESSION: HeaderName = HeaderName::from_static("x-session");
    /// On a request: the two-factor code the server asked for
    /// (`totp_required`).
    pub const TOTP: HeaderName = HeaderName::from_static("x-totp");
}

type OnSession = Box<dyn Fn(Option<&Session>) + Send + Sync>;
type AskTotp = Box<dyn Fn(&Sent, &ApiError) -> BoxFuture<'static, Option<String>> + Send + Sync>;

/// The session the middleware send and drop.
pub struct SessionStore {
    session: RwLock<Option<Session>>,
    on_session: Option<OnSession>,
    totp: Option<AskTotp>,
}

impl SessionStore {
    /// A store sending `session` (a JWT from a login, or from a backend).
    pub fn new(session: Option<Session>) -> Self {
        Self {
            session: RwLock::new(session),
            on_session: None,
            totp: None,
        }
    }

    /// Calls `on_session` with each new session, and `None` once it is
    /// dropped (a 401 for it).
    #[must_use]
    pub fn on_session(
        mut self,
        on_session: impl Fn(Option<&Session>) + Send + Sync + 'static,
    ) -> Self {
        self.on_session = Some(Box::new(on_session));
        self
    }

    /// Asks `totp` for the two-factor code a 401 `totp_required` wants
    /// (the error that 401, or the `wrong_credentials` a wrong code got);
    /// `None`: cancelled, the 401 stands. Without it, that 401 stands.
    #[must_use]
    pub fn on_totp(
        mut self,
        totp: impl Fn(&Sent, &ApiError) -> BoxFuture<'static, Option<String>> + Send + Sync + 'static,
    ) -> Self {
        self.totp = Some(Box::new(totp));
        self
    }

    /// The session sent.
    pub fn session(&self) -> Option<Session> {
        self.session.read().ok()?.clone()
    }

    /// Sends `session` from now; calls `on_session`.
    pub fn set_session(&self, session: Option<Session>) {
        if let Ok(mut kept) = self.session.write() {
            kept.clone_from(&session);
        }
        if let Some(on_session) = &self.on_session {
            on_session(session.as_ref());
        }
    }

    /// The code `on_totp` gives, if set.
    pub async fn totp(&self, sent: &Sent, error: &ApiError) -> Option<String> {
        let ask = self.totp.as_ref()?;
        ask(sent, error).await
    }
}

/// `value` as a header's.
fn value(value: &str) -> Result<HeaderValue, ApiError> {
    HeaderValue::from_str(value).map_err(|error| ApiError::wrap(error, Kind::Unknown))
}

/// Sends `Authorization: Bearer token`: a fixed token, nothing else.
pub fn token(token: impl Into<String>) -> impl Middleware {
    Token(format!("Bearer {}", token.into()))
}

struct Token(String);

impl Middleware for Token {
    fn before<'a>(&'a self, sent: &'a mut Sent) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            sent.headers.insert(AUTHORIZATION, value(&self.0)?);
            Ok(())
        })
    }
}

/// Sends the store's session as `Authorization: Bearer …` (none for a
/// login, `session_create`); a 401 for it drops it, but one about a
/// two-factor code (`totp_required`, or any 401 to a request that sent
/// `X-Totp`: [`totp`]'s).
pub fn session(store: Arc<SessionStore>) -> impl Middleware {
    SessionAuth(store)
}

struct SessionAuth(Arc<SessionStore>);

impl Middleware for SessionAuth {
    fn before<'a>(&'a self, sent: &'a mut Sent) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async move {
            if sent.http.operation == SESSION_CREATE.id {
                return Ok(());
            }
            let Some(current) = self.0.session() else {
                return Ok(());
            };
            let bearer = value(&format!("Bearer {}", current.token))?;
            sent.headers.insert(AUTHORIZATION, bearer);
            Ok(())
        })
    }

    fn after<'a>(
        &'a self,
        sent: &'a mut Sent,
        mut answer: Answer,
        _: Retry<'a>,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        Box::pin(async move {
            if answer.status != 401 || !sent.headers.contains_key(AUTHORIZATION) {
                return Ok(answer);
            }
            if sent.headers.contains_key(header::TOTP) {
                return Ok(answer);
            }
            let error = answer.error().await?;
            if error.reason.as_deref() != Some(reason::TOTP_REQUIRED) {
                self.0.set_session(None);
            }
            Ok(answer)
        })
    }
}

/// A 401 `totp_required` (or `wrong_credentials` for a sent `X-Totp`)
/// asks [`SessionStore::totp`] for the code and retries with `X-Totp`;
/// cancelled, the 401 stands. Add it before [`session`], so `session` sees
/// the retried answer.
pub fn totp(store: Arc<SessionStore>) -> impl Middleware {
    Totp(store)
}

struct Totp(Arc<SessionStore>);

impl Middleware for Totp {
    fn after<'a>(
        &'a self,
        sent: &'a mut Sent,
        mut answer: Answer,
        retry: Retry<'a>,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        Box::pin(async move {
            if answer.status != 401 {
                return Ok(answer);
            }
            let error = answer.error().await?;
            let asks = if sent.headers.contains_key(header::TOTP) {
                reason::WRONG_CREDENTIALS
            } else {
                reason::TOTP_REQUIRED
            };
            if error.reason.as_deref() != Some(asks) {
                return Ok(answer);
            }
            let Some(code) = self.0.totp(sent, &error).await else {
                return Ok(answer);
            };
            sent.headers.insert(header::TOTP, value(&code)?);
            retry.send(sent.clone()).await
        })
    }
}

/// An answer's `X-Session` (a renewed session) becomes the store's
/// session.
pub fn renew(store: Arc<SessionStore>) -> impl Middleware {
    Renew(store)
}

struct Renew(Arc<SessionStore>);

impl Middleware for Renew {
    fn after<'a>(
        &'a self,
        _: &'a mut Sent,
        answer: Answer,
        _: Retry<'a>,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        Box::pin(async move {
            let Some(renewed) = answer.headers.get(header::SESSION) else {
                return Ok(answer);
            };
            let token = renewed
                .to_str()
                .map_err(|error| ApiError::wrap(error, Kind::Unknown))?;
            let session =
                Session::parse(token).map_err(|error| ApiError::wrap(error, Kind::Unknown))?;
            self.0.set_session(Some(session));
            Ok(answer)
        })
    }
}
