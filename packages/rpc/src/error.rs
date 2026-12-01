//! Why a call returned no result: an [`Error`], built where it failed; and
//! the one retry and rate-limit policy, read from it.

use std::fmt;

use error::Kind;

use crate::RawJson;

/// Why a call returned no result. Each message is for people and never
/// names an endpoint's URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The HTTP execution timed out (retryable).
    Timeout(String),
    /// No endpoint could be reached (retryable).
    Unreachable(String),
    /// The endpoint answered with a non-success HTTP status (429, 502, 503
    /// and 504 retryable).
    HttpStatus(u16, String),
    /// A response exceeded the endpoint's `rpc.max_response_bytes`.
    TooLarge(String),
    /// The response is not valid JSON-RPC, or not the requested type.
    InvalidResponse(String),
    /// Refused before sending (params, an empty batch).
    InvalidRequest(String),
    /// An [`crate::Endpoint`] (its URL or a setting) or a route is invalid.
    InvalidConfiguration(String),
    /// The node answered with a JSON-RPC error object.
    Remote(Failure),
}

/// A JSON-RPC error object returned by the server for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// JSON-RPC error code.
    pub code: i64,
    /// Server-controlled message; operators see it (truncated) in
    /// [`fmt::Display`], end users should not.
    pub message: String,
    /// Optional server-controlled detail.
    pub data: Option<RawJson>,
}

impl Error {
    /// Whether repeating the request may succeed: a timeout, an unreachable
    /// node, HTTP 429/502/503/504, or a rate limit
    /// ([`Self::is_rate_limited`]). Any other error object is the node's
    /// answer, so repeating it repeats the answer.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Timeout(_) | Self::Unreachable(_) => true,
            Self::HttpStatus(status, _) => matches!(status, 429 | 502 | 503 | 504),
            Self::Remote(failure) => failure.is_rate_limited(),
            _ => false,
        }
    }

    /// Whether the node refused for a rate limit: HTTP 429, or an error
    /// object [`Failure::is_rate_limited`] says is one.
    #[must_use]
    pub fn is_rate_limited(&self) -> bool {
        match self {
            Self::HttpStatus(status, _) => *status == 429,
            Self::Remote(failure) => failure.is_rate_limited(),
            _ => false,
        }
    }

    /// Whether the node is not at what was asked yet: an error object
    /// [`Failure::is_not_ready`] says is one. No failure: the node answered.
    #[must_use]
    pub fn is_not_ready(&self) -> bool {
        matches!(self, Self::Remote(failure) if failure.is_not_ready())
    }

    /// Whether the work was refused before sending, so no node was asked.
    #[must_use]
    pub const fn is_local(&self) -> bool {
        matches!(self, Self::InvalidRequest(_))
    }

    /// A short name for logs: `timeout`, `connect`, `http_429`, `too_large`,
    /// `invalid_response`, `invalid_request`, `invalid_configuration`, or
    /// `rpc_{code}` for an error object.
    #[must_use]
    pub fn label(&self) -> String {
        let name = match self {
            Self::Remote(failure) => return format!("rpc_{}", failure.code),
            Self::HttpStatus(status, _) => return format!("http_{status}"),
            Self::Timeout(_) => "timeout",
            Self::Unreachable(_) => "connect",
            Self::TooLarge(_) => "too_large",
            Self::InvalidResponse(_) => "invalid_response",
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidConfiguration(_) => "invalid_configuration",
        };
        name.to_owned()
    }

    /// This error as one nonzero number, for lock-free counters: [`REMOTE`]
    /// plus an error object's code, [`HTTP`] plus a status, else its own.
    pub(crate) fn code(&self) -> u64 {
        match self {
            Self::InvalidConfiguration(_) => 1,
            Self::InvalidRequest(_) => 2,
            Self::Timeout(_) => 3,
            Self::Unreachable(_) => 4,
            Self::TooLarge(_) => 5,
            Self::InvalidResponse(_) => 6,
            Self::HttpStatus(status, _) => HTTP | u64::from(*status),
            Self::Remote(failure) => REMOTE | u64::from(failure.code as u32),
        }
    }

    /// What a [`Self::code`] says, with no message from the node; `None`
    /// for zero or a code no error has.
    pub(crate) fn describe(code: u64) -> Option<String> {
        if code & REMOTE != 0 {
            let code = code as u32 as i32;
            return Some(format!("JSON-RPC call failed with code {code}"));
        }
        if code & !0xFFFF == HTTP {
            let status = code as u16;
            return Some(format!("JSON-RPC endpoint returned HTTP {status}"));
        }
        let text = match code {
            1 => "JSON-RPC endpoint configuration is invalid",
            2 => "JSON-RPC request is invalid",
            3 => "JSON-RPC request timed out",
            4 => "JSON-RPC transport is unavailable",
            5 => "JSON-RPC response exceeded its configured limit",
            6 => "JSON-RPC endpoint returned an invalid response",
            _ => return None,
        };
        Some(text.to_owned())
    }
}

/// The bit of an [`Error::code`] that marks an error object's code.
const REMOTE: u64 = 1 << 32;

/// The bit of an [`Error::code`] that marks an HTTP status, in its low 16 bits.
const HTTP: u64 = 1 << 16;

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::Remote(failure)
    }
}

/// Its message; an error object's code and the node's message, cut, never
/// its data.
impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout(message)
            | Self::Unreachable(message)
            | Self::HttpStatus(_, message)
            | Self::TooLarge(message)
            | Self::InvalidResponse(message)
            | Self::InvalidRequest(message)
            | Self::InvalidConfiguration(message) => formatter.write_str(message),
            Self::Remote(failure) => fmt::Display::fmt(failure, formatter),
        }
    }
}

impl std::error::Error for Error {}

/// Timeout deadline exceeded; HTTP 429 resource exhausted, any other status
/// unavailable (metadata `status`); unreachable, too large, an invalid
/// response and an error object unavailable (metadata `code`); an invalid
/// configuration a failed precondition; an invalid request an invalid
/// argument. The reason is the variant's, in snake case.
impl error::Classify for Error {
    fn kind(&self) -> Kind {
        match self {
            Self::Timeout(_) => Kind::DeadlineExceeded,
            Self::HttpStatus(429, _) => Kind::ResourceExhausted,
            Self::InvalidConfiguration(_) => Kind::FailedPrecondition,
            Self::InvalidRequest(_) => Kind::InvalidArgument,
            _ => Kind::Unavailable,
        }
    }

    fn reason(&self) -> Option<&'static str> {
        Some(match self {
            Self::Timeout(_) => "timeout",
            Self::Unreachable(_) => "unreachable",
            Self::HttpStatus(..) => "http_status",
            Self::TooLarge(_) => "response_too_large",
            Self::InvalidResponse(_) => "invalid_response",
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidConfiguration(_) => "invalid_configuration",
            Self::Remote(_) => "remote",
        })
    }

    fn details(&self) -> error::Details {
        let mut details = error::Details::default();
        let (key, value) = match self {
            Self::HttpStatus(status, _) => ("status", status.to_string()),
            Self::Remote(failure) => ("code", failure.code.to_string()),
            _ => return details,
        };
        details.metadata.insert(key.to_owned(), value);
        details
    }
}

impl std::error::Error for Failure {}

/// The most characters of a node's message a [`Failure`] shows.
const SHOWN: usize = 200;

impl Failure {
    /// The node's message cut to its first 200 characters, `…` when cut.
    #[must_use]
    pub fn shown(&self) -> String {
        let mut shown: String = self.message.chars().take(SHOWN).collect();
        if shown.len() < self.message.len() {
            shown.push('…');
        }
        shown
    }

    /// Whether the code is in the implementation-defined server range `-32099..=-32000`.
    #[must_use]
    pub const fn is_server_error(&self) -> bool {
        self.code >= -32_099 && self.code <= -32_000
    }

    /// Whether the node refused for a rate or size limit, so the same call
    /// may succeed later: `-32005` ("limit exceeded"), or `-32003` when its
    /// message says "rate limit" or "request limit".
    #[must_use]
    pub fn is_rate_limited(&self) -> bool {
        let message = self.message.to_ascii_lowercase();
        match self.code {
            -32_005 => true,
            -32_003 => message.contains("rate limit") || message.contains("request limit"),
            _ => false,
        }
    }

    /// Whether the node has not reached the block asked for yet: `-32602`
    /// saying the range "extends beyond current head" (reth, Erigon). It
    /// answered; the block comes later.
    #[must_use]
    pub fn is_not_ready(&self) -> bool {
        self.code == -32_602 && self.message.contains("beyond current head")
    }

    /// Whether the node refused because it does not serve the method, so
    /// another node may: `-32601` (method not found), or Tatum's `-16401`
    /// (a method of paid plans only).
    #[must_use]
    pub const fn is_unserved(&self) -> bool {
        matches!(self.code, -32_601 | -16_401)
    }
}

/// The code and the node's message, cut ([`Failure::shown`]).
impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "JSON-RPC call failed with code {}: {}",
            self.code,
            self.shown()
        )
    }
}

#[cfg(test)]
mod tests {
    use error::Kind;

    use super::{Error, Failure};

    fn failure(code: i64, message: &str) -> Error {
        Failure {
            code,
            message: message.to_owned(),
            data: None,
        }
        .into()
    }

    fn rejected(status: u16) -> Error {
        Error::HttpStatus(status, "rejected".to_owned())
    }

    #[test]
    fn a_rate_limit_stays_remote_and_is_retryable() {
        for (code, message) in [
            (-32_005, "Rate limit exceeded"),
            (-32_005, "query returned more than 10000 results"),
            (-32_003, "daily request limit reached"),
        ] {
            let error = failure(code, message);
            assert!(error.is_rate_limited() && error.is_retryable(), "{message}");
        }
        for (code, message) in [
            (-32_003, "transaction rejected"),
            (-32_003, "exceeds block gas limit"),
            (-32_000, "execution reverted"),
            (-32_601, "the method does not exist"),
        ] {
            let error = failure(code, message);
            assert!(
                !error.is_rate_limited() && !error.is_retryable(),
                "{message}"
            );
        }
        let slow = rejected(429);
        assert!(slow.is_retryable() && slow.is_rate_limited());
        let busy = rejected(503);
        assert!(busy.is_retryable() && !busy.is_rate_limited());
    }

    #[test]
    fn a_method_the_node_does_not_serve_is_unserved() {
        let unserved = |code, message: &str| {
            Failure {
                code,
                message: message.to_owned(),
                data: None,
            }
            .is_unserved()
        };
        assert!(unserved(-32_601, "Method not found"));
        assert!(unserved(
            -16_401,
            "Method 'getTokenAccountsByOwner' is available for paid plans only."
        ));
        assert!(!unserved(-32_000, "execution reverted"));
        assert!(!unserved(
            -32_016,
            "Minimum context slot has not been reached"
        ));
    }

    #[test]
    fn every_reason_and_remote_code_round_trips() {
        let timeout = Error::Timeout("slow".to_owned());
        assert_eq!(
            Error::describe(timeout.code()).as_deref(),
            Some("JSON-RPC request timed out")
        );
        assert_eq!(
            Error::describe(rejected(429).code()).as_deref(),
            Some("JSON-RPC endpoint returned HTTP 429")
        );
        for code_ in [-32_000, -32_601, 0, 1, i64::from(i32::MIN)] {
            let shown = Error::describe(failure(code_, "secret").code());
            assert_eq!(
                shown,
                Some(format!("JSON-RPC call failed with code {code_}"))
            );
        }
        assert_eq!(Error::describe(0), None);
    }

    #[test]
    fn a_remote_failure_shows_the_nodes_message_truncated() {
        let shown = failure(-32_005, "Rate limit exceeded").to_string();
        assert_eq!(
            shown,
            "JSON-RPC call failed with code -32005: Rate limit exceeded"
        );
        let long = failure(-32_000, &"x".repeat(500)).to_string();
        assert!(long.ends_with(&format!("{}…", "x".repeat(200))), "{long}");
    }

    #[test]
    fn a_remote_failure_is_unavailable_with_its_code() {
        let remote = error::Error::from(failure(-32_000, "reverted"));
        assert_eq!(remote.kind, Kind::Unavailable);
        assert_eq!(remote.reason.as_deref(), Some("remote"));
        assert_eq!(remote.details.metadata["code"], "-32000");
        assert!(matches!(remote.find::<Error>(), Some(Error::Remote(_))));
        let limited = error::Error::from(rejected(429));
        assert_eq!(limited.kind, Kind::ResourceExhausted);
        assert_eq!(limited.details.metadata["status"], "429");
    }
}
