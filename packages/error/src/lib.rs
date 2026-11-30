//! One error for every layer, after gRPC's `google.rpc.Status`: a [`Kind`]
//! (gRPC's status codes), a message for people, a fixed machine
//! [`reason`](Error::reason) a client acts on, [`Details`] (the fields that
//! failed their check, string metadata), and the error that caused it.
//!
//! The cause is kept, never sent: [`std::error::Error::source`] walks it,
//! `{:#}` prints it after the message. The JSON body is
//! `{kind, message, reason?, details?: {fields?, metadata?}}`; it parses back
//! the same.
//!
//! Features map other layers into it: `diesel` (database errors by kind),
//! `axum` (an HTTP response), `utoipa` (the body's schema).

use std::{borrow::Cow, collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

#[cfg(feature = "axum")]
mod axum;
#[cfg(feature = "diesel")]
mod diesel;

/// What kind of failure an [`Error`] is: gRPC's status codes but `OK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The caller gave up (499).
    Cancelled,
    /// A failure nothing better describes (500).
    Unknown,
    /// Malformed input: a value failing its check (400).
    InvalidArgument,
    /// The work did not finish in time (504).
    DeadlineExceeded,
    /// What the input names is not kept (404).
    NotFound,
    /// What the input would create is kept already (409).
    AlreadyExists,
    /// Who is calling is known, but may not (403).
    PermissionDenied,
    /// A quota or rate limit is used up (429).
    ResourceExhausted,
    /// Well formed, but the current state refuses it (422).
    FailedPrecondition,
    /// A concurrent change won; trying again may work (409).
    Aborted,
    /// A value past its valid range (400).
    OutOfRange,
    /// Not done here (501).
    Unimplemented,
    /// This side failed: a bug, a broken invariant (500).
    Internal,
    /// A dependency is down or busy; trying again later may work (503).
    Unavailable,
    /// Data is lost or corrupt (500).
    DataLoss,
    /// Who is calling is not known (401).
    Unauthenticated,
}

impl Kind {
    /// Its HTTP status code.
    #[must_use]
    pub const fn http_status(self) -> u16 {
        match self {
            Self::Cancelled => 499,
            Self::Unknown | Self::Internal | Self::DataLoss => 500,
            Self::InvalidArgument | Self::OutOfRange => 400,
            Self::DeadlineExceeded => 504,
            Self::NotFound => 404,
            Self::AlreadyExists | Self::Aborted => 409,
            Self::PermissionDenied => 403,
            Self::ResourceExhausted => 429,
            Self::FailedPrecondition => 422,
            Self::Unimplemented => 501,
            Self::Unavailable => 503,
            Self::Unauthenticated => 401,
        }
    }
}

/// One input field that failed its check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct Field {
    /// The field's path in the input: `email`, `outputs.0.amount`.
    pub field: String,
    /// What is wrong with it, for people.
    pub message: String,
}

/// What a client needs past the reason: the fields that failed their check
/// and string metadata (`{"scope": "…"}`). Each part is absent when empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct Details {
    /// The input fields that failed their check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// Metadata of the reason, as strings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
}

impl Details {
    /// Whether it holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.metadata.is_empty()
    }
}

/// The error that caused an [`Error`].
type Source = Box<dyn std::error::Error + Send + Sync + 'static>;

/// A failure: its kind, its message, what a client acts on, and its cause.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct Error {
    /// What kind of failure.
    pub kind: Kind,
    /// What went wrong, for people.
    pub message: String,
    /// A fixed machine string a client acts on: `totp_required`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "utoipa", schema(value_type = Option<String>, nullable = false))]
    pub reason: Option<Cow<'static, str>>,
    /// The fields that failed and the reason's metadata.
    #[serde(default, skip_serializing_if = "Details::is_empty")]
    pub details: Details,
    /// The error that caused it: kept for logs, never sent.
    #[serde(skip)]
    source: Option<Source>,
}

impl Error {
    /// A failure of `kind` saying `message`.
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            reason: None,
            details: Details::default(),
            source: None,
        }
    }

    /// A failure of `kind` caused by `source`, saying what `source` says.
    pub fn wrap(kind: Kind, source: impl Into<Source>) -> Self {
        let source = source.into();
        Self::new(kind, source.to_string()).caused_by(source)
    }

    /// The caller gave up.
    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(Kind::Cancelled, message)
    }

    /// A failure nothing better describes.
    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(Kind::Unknown, message)
    }

    /// Malformed input.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(Kind::InvalidArgument, message)
    }

    /// The work did not finish in time.
    pub fn deadline_exceeded(message: impl Into<String>) -> Self {
        Self::new(Kind::DeadlineExceeded, message)
    }

    /// What the input names is not kept.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(Kind::NotFound, message)
    }

    /// What the input would create is kept already.
    pub fn already_exists(message: impl Into<String>) -> Self {
        Self::new(Kind::AlreadyExists, message)
    }

    /// Who is calling may not do it.
    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self::new(Kind::PermissionDenied, message)
    }

    /// A quota or rate limit is used up.
    pub fn resource_exhausted(message: impl Into<String>) -> Self {
        Self::new(Kind::ResourceExhausted, message)
    }

    /// Well formed, but the current state refuses it.
    pub fn failed_precondition(message: impl Into<String>) -> Self {
        Self::new(Kind::FailedPrecondition, message)
    }

    /// A concurrent change won.
    pub fn aborted(message: impl Into<String>) -> Self {
        Self::new(Kind::Aborted, message)
    }

    /// A value past its valid range.
    pub fn out_of_range(message: impl Into<String>) -> Self {
        Self::new(Kind::OutOfRange, message)
    }

    /// Not done here.
    pub fn unimplemented(message: impl Into<String>) -> Self {
        Self::new(Kind::Unimplemented, message)
    }

    /// This side failed.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(Kind::Internal, message)
    }

    /// A dependency is down or busy.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(Kind::Unavailable, message)
    }

    /// Data is lost or corrupt.
    pub fn data_loss(message: impl Into<String>) -> Self {
        Self::new(Kind::DataLoss, message)
    }

    /// Who is calling is not known.
    pub fn unauthenticated(message: impl Into<String>) -> Self {
        Self::new(Kind::Unauthenticated, message)
    }

    /// The same, with `reason`.
    #[must_use]
    pub fn reason(mut self, reason: impl Into<Cow<'static, str>>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The same, with field `field` failing for `message`.
    #[must_use]
    pub fn field(mut self, field: impl Into<String>, message: impl Into<String>) -> Self {
        self.details.fields.push(Field {
            field: field.into(),
            message: message.into(),
        });
        self
    }

    /// The same, with metadata `key` set to `value`.
    #[must_use]
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.details.metadata.insert(key.into(), value.into());
        self
    }

    /// The same, saying `message` instead.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    /// The same, caused by `source`.
    #[must_use]
    pub fn caused_by(mut self, source: impl Into<Source>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Whether its reason is `reason`.
    #[must_use]
    pub fn is(&self, reason: &str) -> bool {
        self.reason.as_deref() == Some(reason)
    }
}

/// Its message; `{:#}` adds each cause after a `: `.
impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)?;
        if formatter.alternate() {
            let mut cause = std::error::Error::source(self);
            while let Some(error) = cause {
                write!(formatter, ": {error}")?;
                cause = error.source();
            }
        }
        Ok(())
    }
}

/// Every part, its cause too.
impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Error")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("reason", &self.reason)
            .field("details", &self.details)
            .field("source", &self.source)
            .finish()
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_body_has_each_part_only_when_set() {
        let plain = serde_json::to_value(Error::not_found("no such wallet")).unwrap();
        assert_eq!(
            plain,
            json!({"kind": "not_found", "message": "no such wallet"})
        );
        let full = Error::invalid_argument("bad input")
            .reason("weak_password")
            .field("password", "at least 12 characters")
            .with("min", "12");
        assert_eq!(
            serde_json::to_value(&full).unwrap(),
            json!({
                "kind": "invalid_argument",
                "message": "bad input",
                "reason": "weak_password",
                "details": {
                    "fields": [{"field": "password", "message": "at least 12 characters"}],
                    "metadata": {"min": "12"},
                },
            })
        );
    }

    #[test]
    fn a_body_parses_back_the_same() {
        let body = json!({
            "kind": "permission_denied",
            "message": "no",
            "reason": "missing_scope",
            "details": {"metadata": {"scope": "wallets:read"}},
        });
        let error: Error = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(error.kind, Kind::PermissionDenied);
        assert!(error.is("missing_scope"));
        assert_eq!(serde_json::to_value(&error).unwrap(), body);
    }

    #[test]
    fn a_wrapped_error_keeps_its_cause_and_never_sends_it() {
        let cause = std::io::Error::other("disk gone");
        let error = Error::wrap(Kind::Unavailable, cause).message("store down");
        assert_eq!(error.to_string(), "store down");
        assert_eq!(format!("{error:#}"), "store down: disk gone");
        let source = std::error::Error::source(&error).unwrap();
        assert!(source.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({"kind": "unavailable", "message": "store down"})
        );
    }

    #[test]
    fn a_kind_has_its_http_status() {
        assert_eq!(Kind::Unauthenticated.http_status(), 401);
        assert_eq!(Kind::FailedPrecondition.http_status(), 422);
        assert_eq!(Kind::AlreadyExists.http_status(), 409);
    }
}
