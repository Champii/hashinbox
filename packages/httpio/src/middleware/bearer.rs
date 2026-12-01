//! The request's bearer token: `Authorization: Bearer …`, or, on a GET
//! without that header, `?token=` (an `EventSource` sets no header).

use std::fmt;

use axum::{
    extract::Request,
    http::{Method, header::AUTHORIZATION},
    middleware::Next,
    response::Response,
};

use super::{HasExtensions, Middleware};

/// The token found; `Debug` is redacted.
#[derive(Clone)]
struct Bearer(String);

impl fmt::Debug for Bearer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Bearer([REDACTED])")
    }
}

/// An `Authorization` header that is not `Bearer <token>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Malformed;

/// Puts the request's bearer token in it. None passes; a malformed
/// `Authorization` is answered `reject()`.
#[derive(Clone)]
pub struct BearerMiddleware {
    reject: fn() -> Response,
}

impl BearerMiddleware {
    /// A malformed `Authorization` answered `reject()`.
    #[must_use]
    pub const fn new(reject: fn() -> Response) -> Self {
        Self { reject }
    }

    /// The token it found in `request`, as sent.
    pub fn get(request: &impl HasExtensions) -> Option<&str> {
        let bearer = request.extensions().get::<Bearer>()?;
        Some(&bearer.0)
    }

    /// The token `request` sends, if any; [`Malformed`] when
    /// `Authorization` is not `Bearer <token>`.
    fn token(request: &Request) -> Result<Option<String>, Malformed> {
        if let Some(header) = request.headers().get(AUTHORIZATION) {
            let header = header.to_str().map_err(|_| Malformed)?;
            let (scheme, token) = header.split_once(' ').ok_or(Malformed)?;
            let token = token.trim();
            if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
                return Err(Malformed);
            }
            return Ok(Some(token.to_owned()));
        }
        if request.method() != Method::GET {
            return Ok(None);
        }
        let query = request.uri().query().unwrap_or_default();
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        let token = pairs.find(|(name, _)| name == "token");
        Ok(token.map(|(_, token)| token.into_owned()))
    }
}

impl Middleware for BearerMiddleware {
    type Output = Response;

    async fn run(self, mut request: Request, next: Next) -> Response {
        match Self::token(&request) {
            Ok(Some(token)) => {
                request.extensions_mut().insert(Bearer(token));
            }
            Ok(None) => {}
            Err(Malformed) => return (self.reject)(),
        }
        next.run(request).await
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;

    use super::*;

    fn token(method: Method, uri: &str, header: Option<&str>) -> Result<Option<String>, Malformed> {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(header) = header {
            request = request.header(AUTHORIZATION, header);
        }
        BearerMiddleware::token(&request.body(Body::empty()).unwrap())
    }

    #[test]
    fn the_header_wins_then_a_get_query() {
        let header = Some("bearer  abc ");
        assert_eq!(
            token(Method::POST, "/?token=q", header),
            Ok(Some("abc".into()))
        );
        assert_eq!(
            token(Method::GET, "/?a=1&token=q", None),
            Ok(Some("q".into()))
        );
        assert_eq!(token(Method::POST, "/?token=q", None), Ok(None));
        assert_eq!(token(Method::GET, "/", None), Ok(None));
    }

    #[test]
    fn a_header_not_bearer_is_malformed() {
        for header in ["Basic abc", "Bearer", "Bearer  ", "abc"] {
            assert_eq!(
                token(Method::GET, "/", Some(header)),
                Err(Malformed),
                "{header}"
            );
        }
    }
}
