//! Server-sent events in short-lived responses.
//!
//! A response lives a short while, then ends with a `close` event. The
//! reader reconnects with the last event `id` it read, and the handler
//! resumes the stream from there. So no connection is held long, any
//! deployment (proxy, load balancer, serverless) can carry it, and each
//! reconnect is a new request, its credentials checked again.
//!
//! - [`Codec`]: how one item becomes an event.
//! - [`SseStream`]: how long a response lives, how often it keeps the
//!   connection alive, and how soon the reader reconnects.
//! - [`Cursor`]: where a reconnecting reader resumes.

use std::{convert::Infallible, time::Duration};

use axum::{
    extract::FromRequestParts,
    http::request::Parts,
    response::sse::{Event, KeepAlive, Sse},
};
use futures_util::{Stream, StreamExt as _, future, stream};
use serde::Serialize;
use tokio::time::{Instant, sleep_until};

/// The default lifetime of one response.
pub const LIFETIME: Duration = Duration::from_secs(15);

/// The default keep-alive interval.
pub const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// The default reconnect delay: at once.
pub const RECONNECT: Duration = Duration::ZERO;

/// How one item becomes an event. The item itself is the event's JSON
/// data.
pub trait Codec: Serialize {
    /// The event name; `None` sends none, so the reader sees a `message`.
    fn name(&self) -> Option<&'static str> {
        None
    }

    /// Where a reader resumes after this event, sent as its `id`; `None`
    /// for an event not to resume after.
    fn cursor(&self) -> Option<String> {
        None
    }
}

/// `item` as an event: its name, its cursor as `id`, its JSON data.
fn encode(item: &impl Codec) -> Event {
    let mut event = Event::default();
    if let Some(name) = item.name() {
        event = event.event(name);
    }
    if let Some(cursor) = item.cursor() {
        event = event.id(cursor);
    }
    // Data that does not serialize is sent as none.
    event.clone().json_data(item).unwrap_or(event)
}

/// How a stream of items is answered: in short responses.
#[derive(Clone, Copy, Debug)]
pub struct SseStream {
    lifetime: Duration,
    keep_alive: Duration,
    reconnect: Duration,
}

impl Default for SseStream {
    fn default() -> Self {
        Self {
            lifetime: LIFETIME,
            keep_alive: KEEP_ALIVE,
            reconnect: RECONNECT,
        }
    }
}

impl SseStream {
    /// Lifetime: how long one response lives before it ends with `close`.
    /// Short, so no proxy or deployment limit cuts it first.
    pub fn lifetime(mut self, lifetime: Duration) -> Self {
        self.lifetime = lifetime;
        self
    }

    /// Keep-alive: a comment line sent after this long without an event,
    /// so proxies do not close an idle connection.
    pub fn keep_alive(mut self, keep_alive: Duration) -> Self {
        self.keep_alive = keep_alive;
        self
    }

    /// Reconnect: how long the reader waits before it asks again, sent as
    /// the `retry` of the `close` event.
    pub fn reconnect(mut self, reconnect: Duration) -> Self {
        self.reconnect = reconnect;
        self
    }

    /// `items` as a `text/event-stream` response, each encoded by its
    /// [`Codec`]. At the end of the lifetime: the `close` event (data
    /// `{}`), then the end. Items that end first end the response without
    /// `close`: the stream is done, and the reader should not ask again.
    pub fn respond<T: Codec>(
        self,
        items: impl Stream<Item = T> + Send + 'static,
    ) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
        let end = Instant::now() + self.lifetime;
        let close = Event::default().event("close").data("{}");
        let close = close.retry(self.reconnect);
        let close_if_over = stream::once(async move { (Instant::now() >= end).then_some(close) });
        let events = items
            .map(|item| encode(&item))
            .take_until(sleep_until(end))
            .chain(close_if_over.filter_map(future::ready));
        Sse::new(events.map(Ok)).keep_alive(KeepAlive::new().interval(self.keep_alive))
    }
}

/// Where a reconnecting reader resumes: the last event `id` it read, from
/// the `Last-Event-ID` header (a browser's `EventSource` sends it), else
/// from the `cursor` query; `None` on a first connect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor(pub Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for Cursor {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        let header = parts.headers.get("last-event-id");
        let header = header
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut query = url::form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes());
        let query = query.find(|(key, _)| key == "cursor");
        Ok(Self(
            header.or(query.map(|(_, cursor)| cursor.into_owned())),
        ))
    }
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request, response::IntoResponse as _};

    use super::*;

    /// An item resumed after: a plain event, its number the cursor.
    #[derive(Serialize)]
    struct Tick(u32);

    impl Codec for Tick {
        fn cursor(&self) -> Option<String> {
            Some(self.0.to_string())
        }
    }

    /// A named item, not resumed after.
    #[derive(Serialize)]
    struct Lag {
        missed: u64,
    }

    impl Codec for Lag {
        fn name(&self) -> Option<&'static str> {
            Some("missed")
        }
    }

    /// The whole body of `response`, as text.
    async fn text(
        response: Sse<impl Stream<Item = Result<Event, Infallible>> + Send + 'static>,
    ) -> String {
        let body = Body::new(response.into_response().into_body());
        let mut frames = body.into_data_stream();
        let mut text = String::new();
        while let Some(frame) = frames.next().await {
            text.push_str(&String::from_utf8_lossy(&frame.expect("a frame")));
        }
        text
    }

    /// The cursor of a request to `uri` with `headers`.
    async fn cursor(uri: &str, headers: &[(&str, &str)]) -> Cursor {
        let mut request = Request::builder().uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let (mut parts, ()) = request.body(()).expect("a request").into_parts();
        let Ok(cursor) = Cursor::from_request_parts(&mut parts, &()).await;
        cursor
    }

    #[tokio::test]
    async fn items_pass_as_events_and_end_without_close() {
        let items = stream::iter([Tick(1), Tick(2)]);
        let ticks = text(SseStream::default().respond(items)).await;
        assert_eq!(ticks, "id: 1\ndata: 1\n\nid: 2\ndata: 2\n\n");
        let lag = stream::iter([Lag { missed: 3 }]);
        let lag = text(SseStream::default().respond(lag)).await;
        assert_eq!(lag, "event: missed\ndata: {\"missed\":3}\n\n");
    }

    #[tokio::test]
    async fn a_response_ends_after_its_lifetime_with_close() {
        let items = stream::iter([Tick(1)]).chain(stream::pending());
        let sse = SseStream::default().lifetime(Duration::from_millis(20));
        let text = text(sse.reconnect(Duration::from_secs(2)).respond(items)).await;
        assert_eq!(
            text,
            "id: 1\ndata: 1\n\nevent: close\ndata: {}\nretry: 2000\n\n"
        );
    }

    #[tokio::test]
    async fn an_idle_response_sends_keep_alive_comments() {
        let sse = SseStream::default().lifetime(Duration::from_millis(100));
        let sse = sse.keep_alive(Duration::from_millis(20));
        let text = text(sse.respond(stream::pending::<Tick>())).await;
        assert!(text.matches(":\n\n").count() >= 2, "{text}");
        assert!(
            text.ends_with("event: close\ndata: {}\nretry: 0\n\n"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn the_cursor_is_read_from_the_header_else_the_query() {
        assert_eq!(cursor("/s", &[]).await, Cursor(None));
        assert_eq!(
            cursor("/s?a=1&cursor=7", &[]).await,
            Cursor(Some("7".into()))
        );
        let header = [("last-event-id", "9")];
        assert_eq!(cursor("/s", &header).await, Cursor(Some("9".into())));
        assert_eq!(
            cursor("/s?cursor=7", &header).await,
            Cursor(Some("9".into()))
        );
    }
}
