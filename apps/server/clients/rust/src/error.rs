//! Hand-written: [`ApiError`], the API's error, what every failure becomes:
//! read from an answer (`From<Response>`) or wrapped ([`ApiError::wrap`]).

use std::collections::BTreeMap;
use std::fmt;

use crate::client::{Error, Response};
use crate::models::{Details, Kind};

/// The fixed machine strings of [`ApiError::reason`]: what a client acts on.
pub mod reason {
    /// A login's email, password or two-factor code is wrong, or the
    /// current password or the code of a two-factor change (401).
    pub const WRONG_CREDENTIALS: &str = "wrong_credentials";
    /// The password was right and the user's two-factor code is needed:
    /// ask it, post again (401).
    pub const TOTP_REQUIRED: &str = "totp_required";
    /// A genuine session (or key) no longer accepted: expired, or
    /// invalidated since it was issued (401). Log in again.
    pub const SESSION_EXPIRED: &str = "session_expired";
    /// The caller lacks a scope; details' metadata `scope` names it (403).
    pub const MISSING_SCOPE: &str = "missing_scope";
}

/// Any failure as the API's error: its kind, message, reason, details,
/// and the answer's status (0 when none came). A plain value, made with its
/// fields (`..ApiError::default()`: `unavailable`, status 0, no details);
/// `ApiError::from` turns a [`Response`] or an [`Error`] into one,
/// [`ApiError::wrap`] any error.
#[derive(Debug)]
pub struct ApiError {
    /// Its status: 0 when no answer gave one.
    pub status: u16,
    /// Its kind (`unauthenticated`, `permission_denied`, …).
    pub kind: Kind,
    /// Its message, for people.
    pub message: String,
    /// What a client acts on: one of [`reason`].
    pub reason: Option<String>,
    /// The fields that failed their check, and the reason's metadata:
    /// `{"scope": "…"}`; `response`: an answer's body that did not parse,
    /// its first 1024 characters. Boxed: the error stays small.
    pub details: Box<Details>,
    /// The error it wraps, when not an answer.
    pub cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Default for ApiError {
    fn default() -> Self {
        Self {
            status: 0,
            kind: Kind::Unavailable,
            message: String::new(),
            reason: None,
            details: Box::new(Details {
                fields: None,
                metadata: None,
            }),
            cause: None,
        }
    }
}

/// The kind of a `status` answer whose body is not the API's error: other
/// 5xx `unavailable`, other 4xx `invalid_argument`.
fn status_kind(status: u16) -> Kind {
    match status {
        400 => Kind::InvalidArgument,
        401 => Kind::Unauthenticated,
        403 => Kind::PermissionDenied,
        404 => Kind::NotFound,
        409 => Kind::AlreadyExists,
        422 => Kind::FailedPrecondition,
        429 => Kind::ResourceExhausted,
        499 => Kind::Cancelled,
        501 => Kind::Unimplemented,
        503 => Kind::Unavailable,
        504 => Kind::DeadlineExceeded,
        _ if status >= 500 => Kind::Unavailable,
        _ if status >= 400 => Kind::InvalidArgument,
        _ => Kind::Unknown,
    }
}

/// A non-2xx answer: the API's error when its body is one (a kind this
/// client knows, a message), with its status; else its status's kind,
/// its status, its body's first 1024 characters as
/// `details.metadata.response`.
impl From<Response> for ApiError {
    fn from(response: Response) -> Self {
        let body = serde_json::from_str::<crate::models::Error>(&response.body);
        let Some(body) = body
            .ok()
            .filter(|body| !matches!(body.kind, Kind::Other(_)))
        else {
            let text = response.body.chars().take(1024).collect();
            return Self {
                status: response.status,
                kind: status_kind(response.status),
                message: format!("could not parse the response (HTTP {})", response.status),
                details: Box::new(Details {
                    fields: None,
                    metadata: Some(BTreeMap::from([("response".to_owned(), text)])),
                }),
                ..Self::default()
            };
        };
        Self {
            status: response.status,
            kind: body.kind,
            message: body.message,
            reason: body.reason,
            details: Box::new(body.details.unwrap_or(Details {
                fields: None,
                metadata: None,
            })),
            cause: None,
        }
    }
}

impl ApiError {
    /// `error` as an `ApiError`: itself when it is one; else `kind`, its
    /// message, `error` as `cause`.
    pub fn wrap(error: impl Into<Box<dyn std::error::Error + Send + Sync>>, kind: Kind) -> Self {
        match error.into().downcast::<Self>() {
            Ok(api) => *api,
            Err(error) => Self {
                kind,
                message: error.to_string(),
                cause: Some(error),
                ..Self::default()
            },
        }
    }
}

/// [`Error::Api`] as it is; a transport's error wrapped `unavailable`
/// (an `ApiError` as it is), a decode's `unknown`.
impl<T: std::error::Error + Send + Sync + 'static> From<Error<T>> for ApiError {
    fn from(error: Error<T>) -> Self {
        match error {
            Error::Api(api) => api,
            Error::Transport(error) => Self::wrap(error, Kind::Unavailable),
            Error::Decode(error) => Self::wrap(error, Kind::Unknown),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as _)
    }
}
