//! The default transport, over `reqwest`: [`HttpClient`]. It only sends:
//! the credential is middleware ([`HttpClient::with`]), see
//! [`crate::middleware`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};

use super::{
    Error as CallError, Event, Events, Http, Method, RawEvent, RawEvents, Request, Response,
};
use crate::client::ApiError;
use crate::models::Kind;

/// What a call returns: its answer, or why it failed.
pub type Result<T> = std::result::Result<T, CallError<ApiError>>;

/// A boxed future, as a [`Middleware`] hook returns it.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A request about to be sent, as middleware sees and edits it.
#[derive(Clone, Debug)]
pub struct Sent {
    /// The call: its operation, path, query and body.
    pub http: Http,
    /// Its headers.
    pub headers: HeaderMap,
}

/// An answer, as middleware sees it: its status, its headers, its body
/// (read once asked, then kept).
#[derive(Debug)]
pub struct Answer {
    /// Its HTTP status.
    pub status: u16,
    /// Its headers.
    pub headers: HeaderMap,
    unread: Option<reqwest::Response>,
    read: String,
}

impl Answer {
    /// An answer of `status`, `headers` and `body`: one a middleware makes.
    pub fn new(status: u16, headers: HeaderMap, body: impl Into<String>) -> Self {
        Self {
            status,
            headers,
            unread: None,
            read: body.into(),
        }
    }

    /// Its body's text: read now, or as read before.
    ///
    /// # Errors
    ///
    /// When reading it failed.
    pub async fn text(&mut self) -> std::result::Result<&str, ApiError> {
        if let Some(response) = self.unread.take() {
            self.read = response.text().await.map_err(failed)?;
        }
        Ok(&self.read)
    }

    /// Its error, its body read: as [`ApiError::from`] a [`Response`].
    ///
    /// # Errors
    ///
    /// When reading it failed.
    pub async fn error(&mut self) -> std::result::Result<ApiError, ApiError> {
        let body = self.text().await?.to_owned();
        let status = self.status;
        Ok(ApiError::from(Response { status, body }))
    }
}

/// What an [`HttpClient`] runs around each request: every `before` in the
/// order [`HttpClient::with`] added them (to edit the headers, or refuse it
/// with an error), then the request, then every `after` in that order, each
/// handed the answer the one before returned (to inspect it, keep what it
/// says, or replace it). [`Retry::send`] sends a request (edited or not)
/// through the whole chain again: its final answer. A middleware that
/// retries guards against its own loops. Both hooks do nothing unless
/// implemented.
pub trait Middleware: Send + Sync {
    /// Runs before `sent` goes out.
    fn before<'a>(
        &'a self,
        sent: &'a mut Sent,
    ) -> BoxFuture<'a, std::result::Result<(), ApiError>> {
        let _ = sent;
        Box::pin(std::future::ready(Ok(())))
    }

    /// Runs on `answer` to `sent`: the answer to pass on.
    fn after<'a>(
        &'a self,
        sent: &'a mut Sent,
        answer: Answer,
        retry: Retry<'a>,
    ) -> BoxFuture<'a, std::result::Result<Answer, ApiError>> {
        let _ = (sent, retry);
        Box::pin(std::future::ready(Ok(answer)))
    }
}

/// Sends a request through an [`HttpClient`]'s whole chain again.
#[derive(Clone, Copy)]
pub struct Retry<'a>(&'a HttpClient);

impl<'a> Retry<'a> {
    /// `sent` through every `before`, the request and every `after`: its
    /// final answer.
    pub fn send(self, sent: Sent) -> BoxFuture<'a, std::result::Result<Answer, ApiError>> {
        self.0.attempt(sent)
    }
}

/// The hashinbox API over `reqwest`: a [`super::Client`] and a
/// [`super::Streamer`] for every generated operation. Sessions are
/// middleware ([`Self::with`]). Cheap to clone.
#[derive(Clone)]
pub struct HttpClient {
    base: String,
    http: reqwest::Client,
    timeout: Option<Duration>,
    middleware: Vec<Arc<dyn Middleware>>,
}

impl HttpClient {
    /// A client of the server at `base_url` (`https://pay.example.com`).
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base: base_url.into().trim_end_matches('/').to_owned(),
            http: reqwest::Client::new(),
            timeout: None,
            middleware: Vec::new(),
        }
    }

    /// Sends with `http` (its proxy, TLS, pool, default headers).
    #[must_use]
    pub fn http(mut self, http: reqwest::Client) -> Self {
        self.http = http;
        self
    }

    /// Fails a call not done within `timeout` (a stream: not answered),
    /// `deadline_exceeded`; none unless set.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Adds `middleware` after those added before.
    #[must_use]
    pub fn with(mut self, middleware: impl Middleware + 'static) -> Self {
        self.middleware.push(Arc::new(middleware));
        self
    }

    /// Opens `request`'s server-sent events, typed: a handle reconnecting
    /// across the server's stream windows until it ends, is stopped or
    /// dropped ([`Events`]); each connect runs the middleware.
    ///
    /// # Errors
    ///
    /// The answer's, or the transport's.
    pub async fn stream<R: Request>(&self, request: &R) -> Result<Events<'_, R::Response, Self>>
    where
        R::Response: Event,
    {
        super::open(self, request).await
    }

    /// `http` as a request, middleware not run yet.
    fn prepare(http: Http, accept: &'static str) -> Sent {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static(accept));
        if http.body.is_some() {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        Sent { http, headers }
    }

    /// One attempt of `sent`: every `before`, the request, every `after`.
    fn attempt(&self, mut sent: Sent) -> BoxFuture<'_, std::result::Result<Answer, ApiError>> {
        Box::pin(async move {
            for middleware in &self.middleware {
                middleware.before(&mut sent).await?;
            }
            let mut answer = self.request(&sent).await?;
            for middleware in &self.middleware {
                answer = middleware.after(&mut sent, answer, Retry(self)).await?;
            }
            Ok(answer)
        })
    }

    /// `sent` sent once.
    async fn request(&self, sent: &Sent) -> std::result::Result<Answer, ApiError> {
        let method = match sent.http.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let url = format!("{}{}", self.base, sent.http.path);
        let mut request = self.http.request(method, url).query(&sent.http.query);
        request = request.headers(sent.headers.clone());
        if let Some(body) = &sent.http.body {
            request = request.body(body.clone());
        }
        let response = request.send().await.map_err(failed)?;
        Ok(Answer {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            unread: Some(response),
            read: String::new(),
        })
    }

    /// `work`, failed `deadline_exceeded` past the timeout.
    async fn timed<T>(
        &self,
        work: impl Future<Output = std::result::Result<T, ApiError>>,
    ) -> std::result::Result<T, ApiError> {
        let Some(timeout) = self.timeout else {
            return work.await;
        };
        let Ok(done) = tokio::time::timeout(timeout, work).await else {
            return Err(ApiError {
                kind: Kind::DeadlineExceeded,
                message: format!("no answer within {timeout:?}"),
                ..ApiError::default()
            });
        };
        done
    }
}

impl super::Client for HttpClient {
    type Error = ApiError;

    async fn send(&self, http: Http) -> std::result::Result<Response, ApiError> {
        let sent = Self::prepare(http, "application/json");
        self.timed(async {
            let mut answer = self.attempt(sent).await?;
            answer.text().await?;
            Ok(Response {
                status: answer.status,
                body: answer.read,
            })
        })
        .await
    }
}

impl super::Streamer for HttpClient {
    type Error = ApiError;

    async fn open(
        &self,
        http: Http,
    ) -> std::result::Result<std::result::Result<RawEvents<ApiError>, Response>, ApiError> {
        let sent = Self::prepare(http, "text/event-stream");
        let mut answer = self.timed(self.attempt(sent)).await?;
        if (200..300).contains(&answer.status) {
            return Ok(Ok(events(answer)));
        }
        Ok(Err(Response {
            status: answer.status,
            body: answer.text().await?.to_owned(),
        }))
    }

    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// What `reqwest` failed with: a timeout `deadline_exceeded`, else
/// `unavailable`.
fn failed(error: reqwest::Error) -> ApiError {
    let kind = if error.is_timeout() {
        Kind::DeadlineExceeded
    } else {
        Kind::Unavailable
    };
    ApiError::wrap(error, kind)
}

/// The server-sent events of `answer`: each block up to a blank line, its
/// `event`, `data` (lines joined by `\n`) and `id`; comments and blocks of
/// no data skipped.
fn events(answer: Answer) -> RawEvents<ApiError> {
    let read = answer.read.bytes().filter(|byte| *byte != b'\r').collect();
    let start = Some((answer.unread, read));
    Box::pin(futures_util::stream::unfold(start, |state| async move {
        let (mut unread, mut buffer): (Option<reqwest::Response>, Vec<u8>) = state?;
        loop {
            if let Some(end) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                let block: Vec<u8> = buffer.drain(..end + 2).collect();
                if let Some(event) = parse(&String::from_utf8_lossy(&block)) {
                    return Some((Ok(event), Some((unread, buffer))));
                }
                continue;
            }
            match unread.as_mut()?.chunk().await {
                Ok(Some(bytes)) => buffer.extend(bytes.iter().filter(|byte| **byte != b'\r')),
                Ok(None) => return None,
                Err(error) => return Some((Err(failed(error)), None)),
            }
        }
    }))
}

/// One event block.
fn parse(block: &str) -> Option<RawEvent> {
    let (mut event, mut data, mut id) = (None, Vec::new(), None);
    for line in block.lines() {
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => event = Some(value.to_owned()),
            "data" => data.push(value),
            "id" => id = Some(value.to_owned()),
            _ => {}
        }
    }
    (!data.is_empty()).then(|| RawEvent {
        event: event.unwrap_or_else(|| "message".to_owned()),
        data: data.join("\n"),
        id,
    })
}
