//! An [`Error`] as an HTTP response: its kind's status and its JSON body; a
//! 401 names the `Bearer` scheme. The response keeps the error itself in its
//! extensions (an `Arc<Error>`), so a middleware can log it. A body or query
//! that does not parse is an invalid argument.

use std::sync::Arc;

use axum::{
    Json,
    extract::rejection::{JsonRejection, QueryRejection},
    http::{HeaderValue, StatusCode, header::WWW_AUTHENTICATE},
    response::{IntoResponse, Response},
};

use crate::Error;

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.kind.http_status())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, Json(&self)).into_response();
        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response.extensions_mut().insert(Arc::new(self));
        response
    }
}

/// A body that does not parse as its documented JSON: invalid argument.
impl From<JsonRejection> for Error {
    fn from(error: JsonRejection) -> Self {
        Self::invalid_argument("request body must match the documented JSON schema")
            .caused_by(error)
    }
}

/// An unparsable query string: invalid argument, so the answer is JSON,
/// never axum's plain-text rejection.
impl From<QueryRejection> for Error {
    fn from(error: QueryRejection) -> Self {
        Self::invalid_argument("query parameters must match the documented schema").caused_by(error)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axum::{
        body::Body,
        extract::{FromRequest as _, Query},
        http::Request,
    };

    use super::*;
    use crate::Kind;

    #[tokio::test]
    async fn a_body_that_does_not_parse_is_an_invalid_argument() {
        let request = Request::post("/").body(Body::from("{")).unwrap();
        let rejection = Json::<BTreeMap<String, u32>>::from_request(request, &())
            .await
            .unwrap_err();
        let error = Error::from(rejection);
        assert_eq!(error.kind, Kind::InvalidArgument);
        assert_eq!(
            error.message,
            "request body must match the documented JSON schema"
        );
    }

    #[test]
    fn a_query_that_does_not_parse_is_an_invalid_argument() {
        let uri = "/?limit=many".parse().unwrap();
        let rejection = Query::<BTreeMap<String, u32>>::try_from_uri(&uri).unwrap_err();
        let error = Error::from(rejection);
        assert_eq!(error.kind, Kind::InvalidArgument);
        assert_eq!(
            error.message,
            "query parameters must match the documented schema"
        );
    }

    #[test]
    fn a_response_has_its_kind_status_and_a_401_names_bearer() {
        let response = Error::unauthenticated("who").into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[WWW_AUTHENTICATE], "Bearer");
        let cancelled = Error::cancelled("gone").into_response();
        assert_eq!(cancelled.status().as_u16(), 499);
        assert!(!cancelled.headers().contains_key(WWW_AUTHENTICATE));
        let kept = cancelled.extensions().get::<Arc<Error>>().unwrap();
        assert_eq!(kept.message, "gone");
    }
}
