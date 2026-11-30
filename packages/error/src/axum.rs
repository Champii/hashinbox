//! An [`Error`] as an HTTP response: its kind's status and its JSON body; a
//! 401 names the `Bearer` scheme.

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header::WWW_AUTHENTICATE},
    response::{IntoResponse, Response},
};

use crate::Error;

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.kind.http_status())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, Json(self)).into_response();
        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_has_its_kind_status_and_a_401_names_bearer() {
        let response = Error::unauthenticated("who").into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[WWW_AUTHENTICATE], "Bearer");
        let cancelled = Error::cancelled("gone").into_response();
        assert_eq!(cancelled.status().as_u16(), 499);
        assert!(!cancelled.headers().contains_key(WWW_AUTHENTICATE));
    }
}
