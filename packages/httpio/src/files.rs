//! Embedded files and single-page apps: a [`Mount`] serves [`Embedded`]
//! files under one URL prefix, with a cache policy, an optional fallback
//! page and an optional `/` route.

use std::sync::Arc;

use axum::{
    Router,
    body::{Body, Bytes},
    extract::Path,
    http::{
        HeaderValue, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
    routing::get,
};

/// Files compiled into the binary, keyed by full URL path (`/app.js`):
/// `(url path, bytes)` rows, e.g. written by a build script with
/// `include_bytes!`.
#[derive(Clone, Copy)]
pub struct Embedded(pub &'static [(&'static str, &'static [u8])]);

impl Embedded {
    /// The bytes of the file at URL `path`, or `None` when there is none.
    fn get(&self, path: &str) -> Option<&'static [u8]> {
        let (_, bytes) = self.0.iter().find(|(url, _)| *url == path)?;
        Some(bytes)
    }
}

/// A `Cache-Control` policy.
#[derive(Clone, Copy, Debug)]
pub enum Cache {
    /// `no-cache`: stored, but revalidated before every use.
    NoCache,
    /// `public, max-age=31536000, immutable`: for content-hashed files.
    Immutable,
}

impl Cache {
    const fn value(self) -> HeaderValue {
        match self {
            Self::NoCache => HeaderValue::from_static("no-cache"),
            Self::Immutable => HeaderValue::from_static("public, max-age=31536000, immutable"),
        }
    }
}

/// What `GET /` answers, besides the mount's own prefix.
#[derive(Clone, Copy, Debug)]
pub enum Root {
    /// No `/` route (the default).
    Nothing,
    /// The mount's fallback page.
    Page,
}

/// One URL prefix served from [`Embedded`] files. Defaults: `no-cache`, no
/// fallback (an unknown path is `404`), no `/` route. [`Mount::router`]
/// turns it into an axum [`Router`]; merge several.
pub struct Mount {
    prefix: String,
    files: Embedded,
    cache: Cache,
    fallback: Option<Bytes>,
    root: Root,
}

impl Mount {
    /// Serves `files` under `prefix` (`/assets`; empty or `/` for the
    /// whole site, where the API's own routes still win).
    #[must_use]
    pub fn new(prefix: &str, files: Embedded) -> Self {
        Self {
            prefix: prefix.trim_end_matches('/').to_owned(),
            files,
            cache: Cache::NoCache,
            fallback: None,
            root: Root::Nothing,
        }
    }

    /// One cache policy for every file.
    #[must_use]
    pub const fn cache(mut self, cache: Cache) -> Self {
        self.cache = cache;
        self
    }

    /// Single-page app mode: the prefix itself and every unknown path under it
    /// answer `page` as HTML with `no-cache`. Pass the final page (any
    /// transform already applied).
    #[must_use]
    pub fn fallback(mut self, page: impl Into<Bytes>) -> Self {
        self.fallback = Some(page.into());
        self
    }

    /// What `GET /` answers.
    #[must_use]
    pub const fn root(mut self, root: Root) -> Self {
        self.root = root;
        self
    }

    /// The routes: `<prefix>/{*path}`, plus `<prefix>` and `/` as configured.
    pub fn router(self) -> Router {
        let prefix = self.prefix.clone();
        let root = self.root;
        let mount = Arc::new(self);
        let files = Arc::clone(&mount);
        let mut router = Router::new().route(
            &format!("{prefix}/{{*path}}"),
            get(move |Path(path): Path<String>| {
                let mount = Arc::clone(&files);
                async move { mount.file(&format!("{}/{path}", mount.prefix)) }
            }),
        );
        let page = Arc::clone(&mount);
        let page = get(move || {
            let mount = Arc::clone(&page);
            async move { mount.page() }
        });
        if mount.fallback.is_some() && !prefix.is_empty() {
            router = router.route(&prefix, page.clone());
        }
        match root {
            Root::Nothing => router,
            Root::Page => router.route("/", page),
        }
    }

    /// The file at URL `path`, else the fallback page, else `404`.
    fn file(&self, path: &str) -> Response {
        let Some(bytes) = self.files.get(path) else {
            return self.page();
        };
        let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
        let (_, media) = MEDIA_TYPES
            .iter()
            .find(|(known, _)| *known == extension)
            .unwrap_or(&("", "application/octet-stream"));
        respond(Body::from(bytes), media, self.cache)
    }

    /// The fallback page, or `404` without one.
    fn page(&self) -> Response {
        let Some(page) = &self.fallback else {
            return StatusCode::NOT_FOUND.into_response();
        };
        respond(
            Body::from(page.clone()),
            "text/html; charset=utf-8",
            Cache::NoCache,
        )
    }
}

fn respond(body: Body, media: &'static str, cache: Cache) -> Response {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(media));
    headers.insert(CACHE_CONTROL, cache.value());
    response
}

/// The built-in media types, by file extension.
const MEDIA_TYPES: &[(&str, &str)] = &[
    ("html", "text/html; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("mjs", "text/javascript; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("ico", "image/x-icon"),
    ("json", "application/json"),
    ("map", "application/json"),
    ("woff2", "font/woff2"),
    ("txt", "text/plain; charset=utf-8"),
];

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;

    const FILES: &[(&str, &[u8])] = &[("/app.js", b"js"), ("/assets/icon.svg", b"<svg/>")];

    async fn call(router: &Router, uri: &str) -> Response {
        let request = Request::get(uri).body(Body::empty()).expect("a request");
        router.clone().oneshot(request).await.expect("a response")
    }

    async fn body(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body")
            .to_vec()
    }

    fn spa() -> Router {
        Mount::new("", Embedded(FILES))
            .fallback("<html>index</html>")
            .root(Root::Page)
            .router()
            .merge(
                Mount::new("/assets", Embedded(FILES))
                    .cache(Cache::Immutable)
                    .router(),
            )
    }

    #[tokio::test]
    async fn an_embedded_file_is_served_with_its_type() {
        let response = call(&spa(), "/app.js").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        assert_eq!(response.headers()[CACHE_CONTROL], "no-cache");
        assert_eq!(body(response).await, b"js");
    }

    #[tokio::test]
    async fn an_unknown_page_path_and_the_root_answer_the_fallback() {
        let router = spa();
        for uri in ["/", "/networks", "/networks/btc", "/networks/"] {
            let response = call(&router, uri).await;
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            assert_eq!(response.headers()[CONTENT_TYPE], "text/html; charset=utf-8");
            assert_eq!(body(response).await, b"<html>index</html>");
        }
    }

    #[tokio::test]
    async fn an_unknown_asset_is_not_found_and_a_known_one_is_immutable() {
        let router = spa();
        assert_eq!(
            call(&router, "/assets/nope.svg").await.status(),
            StatusCode::NOT_FOUND
        );
        let found = call(&router, "/assets/icon.svg").await;
        assert_eq!(found.headers()[CONTENT_TYPE], "image/svg+xml");
        assert_eq!(
            found.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
    }
}
