// Hand-written: what the generated operations (operations.go) and models
// (models.go) use, and HTTPClient, the default Client over net/http. cligen
// (via apps/server/build.rs) writes those two files beside this; it never
// touches this file.

package hashinbox

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"reflect"
	"strings"
	"sync"
	"time"
)

// Operation is an operation's static description.
type Operation struct {
	ID        string
	Method    string
	Path      string
	Templates []string
}

// Scopes are the scopes op needs with params, each hole escaped.
func (op Operation) Scopes(params map[string]string) []string {
	scopes := make([]string, len(op.Templates))
	for i, template := range op.Templates {
		scopes[i] = Fill(template, params)
	}
	return scopes
}

// Request is an operation's input, as each generated request struct gives
// it.
type Request interface {
	Operation() Operation
	Params() map[string]string
	Query() url.Values
	Body() ([]byte, error)
}

// Client sends request and decodes a 2xx body into response; a non-2xx
// answer is an *APIError, a transport failure its own error.
type Client interface {
	Do(ctx context.Context, request Request, response any) error
}

// Streamer opens one answer (a window) of request's stream of events,
// with cursor, when not empty, as its `cursor` query (in place of the
// request's own). Open[T] reconnects it into a Stream.
type Streamer interface {
	Open(ctx context.Context, request Request, cursor string) (Events, error)
}

// Events are one answer's raw events; Next returns io.EOF at its end.
type Events interface {
	Next() (RawEvent, error)
	Close() error
}

// RawEvent is one server-sent event, as read.
type RawEvent struct {
	Event string
	Data  string
	ID    string
}

// The reasons an error answers with: what a client acts on, as
// APIError.Reason.
const (
	ReasonWrongCredentials = "wrong_credentials"
	ReasonTOTPRequired     = "totp_required"
	ReasonSessionExpired   = "session_expired"
	ReasonMissingScope     = "missing_scope"
)

// APIError is any failure as the API's error: its kind, message, reason,
// details, and the answer's status (0 when none came). A plain value;
// ErrorFromResponse reads one from an answer, WrapError turns any error
// into one.
type APIError struct {
	Status  int
	Kind    Kind
	Message string
	Reason  string
	// Details are the fields that failed their check, and the reason's
	// metadata: {"scope": "…"}; "response": an answer's body that did not
	// parse, its first 1024 characters.
	Details Details
	Cause   error
}

// ErrorFromResponse is the error of a non-2xx response, its body read
// (and put back, to be read again): in the API's error shape that error,
// with its status; any other body (an HTML 502 from a proxy, an empty
// body, other JSON, as health_get's 503 Report) the kind of its status,
// its text's first 1024 characters as Details.Metadata["response"].
func ErrorFromResponse(response *http.Response) *APIError {
	var raw []byte
	if response.Body != nil {
		var err error
		raw, err = io.ReadAll(response.Body)
		response.Body.Close()
		if err != nil {
			return WrapError(err, transportKind(err))
		}
	}
	response.Body = io.NopCloser(bytes.NewReader(raw))
	return errorOf(response.StatusCode, raw)
}

// WrapError is err as an *APIError, nil for nil: the *APIError it wraps,
// as is; else kind, its message, err as Cause.
func WrapError(err error, kind Kind) *APIError {
	if err == nil {
		return nil
	}
	var api *APIError
	if errors.As(err, &api) {
		return api
	}
	return &APIError{Kind: kind, Message: err.Error(), Cause: err}
}

// transportKind is the kind of what sending failed with: a cancel, a
// timeout, else a network error.
func transportKind(err error) Kind {
	var timeout interface{ Timeout() bool }
	switch {
	case errors.Is(err, context.Canceled):
		return KindCancelled
	case errors.Is(err, context.DeadlineExceeded), errors.As(err, &timeout) && timeout.Timeout():
		return KindDeadlineExceeded
	}
	return KindUnavailable
}

// statusKind is the kind of a status whose body is not the API's error:
// other 5xx unavailable, other 4xx invalid_argument.
func statusKind(status int) Kind {
	switch status {
	case 400:
		return KindInvalidArgument
	case 401:
		return KindUnauthenticated
	case 403:
		return KindPermissionDenied
	case 404:
		return KindNotFound
	case 409:
		return KindAlreadyExists
	case 422:
		return KindFailedPrecondition
	case 429:
		return KindResourceExhausted
	case 499:
		return KindCancelled
	case 501:
		return KindUnimplemented
	case 503:
		return KindUnavailable
	case 504:
		return KindDeadlineExceeded
	}
	if status >= 500 {
		return KindUnavailable
	}
	if status >= 400 {
		return KindInvalidArgument
	}
	return KindUnknown
}

// errorOf is the error of an answer of status and body raw: its body's,
// else its status's kind with the body kept. Every field of details must
// hold both its field and message.
func errorOf(status int, raw []byte) *APIError {
	var body struct {
		Kind    Kind    `json:"kind"`
		Message *string `json:"message"`
		Reason  *string `json:"reason"`
		Details *struct {
			Fields []struct {
				Field   *string `json:"field"`
				Message *string `json:"message"`
			} `json:"fields"`
			Metadata map[string]string `json:"metadata"`
		} `json:"details"`
	}
	unparsed := func() *APIError {
		text := []rune(string(raw))
		return &APIError{
			Status:  status,
			Kind:    statusKind(status),
			Message: fmt.Sprintf("could not parse the response (HTTP %d)", status),
			Details: Details{Metadata: map[string]string{"response": string(text[:min(len(text), 1024)])}},
		}
	}
	if json.Unmarshal(raw, &body) != nil || !body.Kind.known() || body.Message == nil {
		return unparsed()
	}
	e := &APIError{Status: status, Kind: body.Kind, Message: *body.Message}
	if body.Reason != nil {
		e.Reason = *body.Reason
	}
	if body.Details == nil {
		return e
	}
	e.Details.Metadata = body.Details.Metadata
	for _, f := range body.Details.Fields {
		if f.Field == nil || f.Message == nil {
			return unparsed()
		}
		e.Details.Fields = append(e.Details.Fields, Field{Field: *f.Field, Message: *f.Message})
	}
	return e
}

// Unwrap is its Cause.
func (e *APIError) Unwrap() error {
	return e.Cause
}

// Error is its status, kind, reason and message.
func (e *APIError) Error() string {
	text := fmt.Sprintf("hashinbox: HTTP %d", e.Status)
	if e.Kind != "" {
		text += " " + string(e.Kind)
	}
	if e.Reason != "" {
		text += " (" + e.Reason + ")"
	}
	if e.Message != "" {
		text += ": " + e.Message
	}
	return text
}

// known reports whether k is a Kind the API answers with.
func (k Kind) known() bool {
	switch k {
	case KindCancelled, KindUnknown, KindInvalidArgument, KindDeadlineExceeded, KindNotFound, KindAlreadyExists,
		KindPermissionDenied, KindResourceExhausted, KindFailedPrecondition, KindAborted, KindOutOfRange,
		KindUnimplemented, KindInternal, KindUnavailable, KindDataLoss, KindUnauthenticated:
		return true
	}
	return false
}

// Path is request's path, each {name} its parameter, escaped.
func Path(request Request) string {
	return fill(request.Operation().Path, request.Params(), url.PathEscape)
}

// Sent is a request about to be sent, as middleware sees and edits it.
type Sent struct {
	Operation Operation
	// Request is the operation's request: its path, query and body.
	Request Request
	URL     string
	Header  http.Header
	// Body is the JSON body; nil when none.
	Body []byte
}

// Retry sends sent (edited or not) through the whole chain again, every
// Before, the request, every After, and returns its final response.
type Retry func(ctx context.Context, sent *Sent) (*http.Response, error)

// Middleware is what an HTTPClient runs around each request: every Before
// in the order Use added them (to edit the headers, or refuse it with an
// error), then the request, then every After in that order, each handed
// the response the one before returned (to inspect it, keep what it says,
// or replace it; nil keeps it). An After's retry sends sent through the
// whole chain again; a middleware that retries guards against its own
// loops. Hooks run in the caller's goroutine, so a call returns only once
// every hook of every attempt has; a hook's own goroutine is its own. A
// hook reads an error body with ErrorFromResponse, which leaves it to read
// again.
type Middleware struct {
	Before func(ctx context.Context, sent *Sent) error
	After  func(ctx context.Context, sent *Sent, response *http.Response, retry Retry) (*http.Response, error)
}

// HTTPClient is the default Client and Streamer: net/http, JSON, the
// middleware (Use) around each request; sessions are middleware: see
// SessionAuth, TOTP, Renew, Token. Safe for concurrent use once set up.
type HTTPClient struct {
	base       string
	http       *http.Client
	timeout    time.Duration
	userAgent  string
	middleware []Middleware

	backoff    time.Duration // a stream's first wait before reconnecting after an error
	maxBackoff time.Duration // and its longest
}

// Option configures an HTTPClient.
type Option func(*HTTPClient)

// NewClient is a client of the server at baseURL (`https://pay.example`).
func NewClient(baseURL string, opts ...Option) *HTTPClient {
	c := &HTTPClient{
		base:      strings.TrimRight(baseURL, "/"),
		http:      http.DefaultClient,
		userAgent: "hashinbox-go",

		backoff:    500 * time.Millisecond,
		maxBackoff: 8 * time.Second,
	}
	for _, opt := range opts {
		opt(c)
	}
	return c
}

// WithHTTPClient sends through client.
func WithHTTPClient(client *http.Client) Option {
	return func(c *HTTPClient) { c.http = client }
}

// WithTimeout bounds each Do call; a stream is bounded by its ctx only.
func WithTimeout(timeout time.Duration) Option {
	return func(c *HTTPClient) { c.timeout = timeout }
}

// WithUserAgent is the User-Agent sent.
func WithUserAgent(userAgent string) Option {
	return func(c *HTTPClient) { c.userAgent = userAgent }
}

// WithStreamBackoff is how long a Stream waits before reconnecting after
// an error: first, doubling up to most (500 ms and 8 s by default).
func WithStreamBackoff(first, most time.Duration) Option {
	return func(c *HTTPClient) { c.backoff, c.maxBackoff = first, most }
}

// streamBackoff is WithStreamBackoff's.
func (c *HTTPClient) streamBackoff() (time.Duration, time.Duration) {
	return c.backoff, c.maxBackoff
}

// Use adds middleware after those added before; not while it sends.
func (c *HTTPClient) Use(middleware ...Middleware) *HTTPClient {
	c.middleware = append(c.middleware, middleware...)
	return c
}

// Do sends request and decodes a 2xx body into response (nil: dropped);
// any failure is an *APIError.
func (c *HTTPClient) Do(ctx context.Context, request Request, response any) error {
	ctx, cancel := c.bound(ctx)
	defer cancel()
	answer, err := c.exchange(ctx, request, "application/json", "")
	if err != nil {
		return err
	}
	if err := decode(answer, response); err != nil {
		return WrapError(err, KindUnknown)
	}
	return nil
}

// Open opens one answer of request's stream of server-sent events, read
// until its end, ctx's or Close; with cursor, when not empty, as its
// `cursor` query. Each open runs the middleware.
func (c *HTTPClient) Open(ctx context.Context, request Request, cursor string) (Events, error) {
	answer, err := c.exchange(ctx, request, "text/event-stream", cursor)
	if err != nil {
		return nil, err
	}
	lines := bufio.NewScanner(answer.Body)
	lines.Buffer(make([]byte, 0, 64<<10), 16<<20)
	return &sse{body: answer.Body, lines: lines}, nil
}

// bound is ctx bounded by WithTimeout's timeout.
func (c *HTTPClient) bound(ctx context.Context) (context.Context, context.CancelFunc) {
	if c.timeout <= 0 {
		return ctx, func() {}
	}
	return context.WithTimeout(ctx, c.timeout)
}

// exchange sends request through the middleware, with cursor, when not
// empty, as its `cursor` query: the 2xx answer, its body to close, else
// its *APIError.
func (c *HTTPClient) exchange(ctx context.Context, request Request, accept, cursor string) (*http.Response, error) {
	sent, err := c.prepare(request, accept, cursor)
	if err != nil {
		return nil, WrapError(err, KindUnknown)
	}
	exchange := &attempts{client: c}
	response, err := exchange.attempt(ctx, sent)
	exchange.close(response)
	if err != nil {
		return nil, WrapError(err, KindUnknown)
	}
	if response.StatusCode/100 != 2 {
		return nil, ErrorFromResponse(response)
	}
	return response, nil
}

// prepare is request as a request, the middleware not run yet.
func (c *HTTPClient) prepare(request Request, accept, cursor string) (*Sent, error) {
	target := c.base + Path(request)
	query := request.Query()
	if cursor != "" {
		if query == nil {
			query = url.Values{}
		}
		query.Set("cursor", cursor)
	}
	if len(query) > 0 {
		target += "?" + query.Encode()
	}
	body, err := request.Body()
	if err != nil {
		return nil, err
	}
	header := http.Header{}
	header.Set("Accept", accept)
	header.Set("User-Agent", c.userAgent)
	if body != nil {
		header.Set("Content-Type", "application/json")
	}
	return &Sent{Operation: request.Operation(), Request: request, URL: target, Header: header, Body: body}, nil
}

// attempts are one call's attempts: every answer they got, to close all
// but the one returned.
type attempts struct {
	client  *HTTPClient
	mu      sync.Mutex
	answers []*http.Response
}

// attempt is one attempt of sent: every Before, the request, every After;
// it is the Retry each After gets.
func (a *attempts) attempt(ctx context.Context, sent *Sent) (*http.Response, error) {
	for _, m := range a.client.middleware {
		if m.Before == nil {
			continue
		}
		if err := m.Before(ctx, sent); err != nil {
			return nil, err
		}
	}
	var reader io.Reader
	if sent.Body != nil {
		reader = bytes.NewReader(sent.Body)
	}
	outgoing, err := http.NewRequestWithContext(ctx, sent.Operation.Method, sent.URL, reader)
	if err != nil {
		return nil, err
	}
	outgoing.Header = sent.Header.Clone()
	response, err := a.client.http.Do(outgoing)
	if err != nil {
		return nil, WrapError(err, transportKind(err))
	}
	a.mu.Lock()
	a.answers = append(a.answers, response)
	a.mu.Unlock()
	for _, m := range a.client.middleware {
		if m.After == nil {
			continue
		}
		next, err := m.After(ctx, sent, response, a.attempt)
		if err != nil {
			return nil, err
		}
		if next != nil {
			response = next
		}
	}
	return response, nil
}

// close closes every answer's body but kept's.
func (a *attempts) close(kept *http.Response) {
	a.mu.Lock()
	defer a.mu.Unlock()
	for _, answer := range a.answers {
		if answer != kept {
			answer.Body.Close()
		}
	}
}

// decode reads answer's body into response, then closes it. An empty body
// or a nil response decodes nothing; a response of one field `Value` (a
// generated response of no model) is decoded into that field.
func decode(answer *http.Response, response any) error {
	defer answer.Body.Close()
	raw, err := io.ReadAll(answer.Body)
	if err != nil || response == nil || len(bytes.TrimSpace(raw)) == 0 {
		return err
	}
	if v := reflect.ValueOf(response); v.Kind() == reflect.Pointer && v.Elem().Kind() == reflect.Struct {
		t := v.Elem().Type()
		if t.NumField() == 1 && t.Field(0).Name == "Value" && !t.Field(0).Anonymous {
			response = v.Elem().Field(0).Addr().Interface()
		}
	}
	return json.Unmarshal(raw, response)
}

// sse reads server-sent events off a body.
type sse struct {
	body  io.ReadCloser
	lines *bufio.Scanner
}

// Next is the next event with data; io.EOF at the end of the body.
func (s *sse) Next() (RawEvent, error) {
	var event RawEvent
	var data []string
	for s.lines.Scan() {
		line := s.lines.Text()
		if line == "" {
			if data == nil {
				event = RawEvent{}
				continue
			}
			if event.Event == "" {
				event.Event = "message"
			}
			event.Data = strings.Join(data, "\n")
			return event, nil
		}
		field, value, _ := strings.Cut(line, ":")
		value = strings.TrimPrefix(value, " ")
		switch field {
		case "event":
			event.Event = value
		case "data":
			data = append(data, value)
		case "id":
			event.ID = value
		}
	}
	if err := s.lines.Err(); err != nil {
		return RawEvent{}, err
	}
	return RawEvent{}, io.EOF
}

// Close closes the body.
func (s *sse) Close() error {
	return s.body.Close()
}

// Stream is a stream of typed events over as many answers as it takes:
// the server ends each after its window (`event: close`, not delivered)
// and Stream reconnects at once, sending the last event's id as its
// `cursor` query; after a transport error, a cut answer or a 5xx/429 it
// waits first (WithStreamBackoff). It ends at an answer's end without
// `close` (the stream is done, io.EOF), at any other error answer (an
// *APIError, the token checked anew on each reconnect), on Stop (io.EOF),
// or when its ctx ends (ctx's error). Without Stop or ctx's end it keeps
// reconnecting. Next is for one goroutine; Stop and Cursor for any.
type Stream[T any] struct {
	ctx      context.Context
	cancel   context.CancelFunc
	streamer Streamer
	request  Request
	decode   func(RawEvent) (T, bool, error)
	first    time.Duration // the first wait after an error
	most     time.Duration // the longest

	mu      sync.Mutex
	events  Events // the current answer; nil between answers
	lastID  string
	stopped bool
	done    bool
}

// Next returns the next event this client knows, skipping any other,
// reconnecting as it must; io.EOF at the end.
func (s *Stream[T]) Next() (T, error) {
	var zero T
	var wait time.Duration
	for {
		events, done := s.current()
		if done {
			return zero, io.EOF
		}
		if err := s.ctx.Err(); err != nil {
			s.drop()
			if s.isStopped() {
				return zero, io.EOF
			}
			return zero, err
		}
		if events == nil {
			if !s.sleep(wait) {
				continue
			}
			opened, err := s.streamer.Open(s.ctx, s.request, s.Cursor())
			if err != nil {
				if s.ctx.Err() == nil && !retryable(err) {
					s.finish()
					return zero, err
				}
				wait = s.longer(wait)
				continue
			}
			wait = 0
			if !s.hold(opened) {
				continue
			}
			events = opened
		}
		raw, err := events.Next()
		if errors.Is(err, io.EOF) {
			s.finish()
			return zero, io.EOF
		}
		if err != nil {
			s.drop()
			wait = s.longer(wait)
			continue
		}
		if raw.ID != "" {
			s.mu.Lock()
			s.lastID = raw.ID
			s.mu.Unlock()
		}
		if raw.Event == "close" {
			s.drop()
			wait = 0
			continue
		}
		event, ok, err := s.decode(raw)
		if ok || err != nil {
			return event, err
		}
	}
}

// Cursor is the id of the last event read: the `cursor` a reconnect
// resumes from; empty before the first.
func (s *Stream[T]) Cursor() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.lastID
}

// Stop ends the stream for good: its answer closed, no reconnect; Next
// then returns io.EOF.
func (s *Stream[T]) Stop() {
	s.mu.Lock()
	s.stopped = true
	s.mu.Unlock()
	s.cancel()
	s.drop()
}

// Close is Stop.
func (s *Stream[T]) Close() error {
	s.Stop()
	return nil
}

// current is its answer, and whether it is done.
func (s *Stream[T]) current() (Events, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.events, s.done
}

// hold keeps events as its answer; false (events closed) once stopped.
func (s *Stream[T]) hold(events Events) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.stopped {
		events.Close()
		return false
	}
	s.events = events
	return true
}

// drop closes its answer, if any.
func (s *Stream[T]) drop() {
	s.mu.Lock()
	events := s.events
	s.events = nil
	s.mu.Unlock()
	if events != nil {
		events.Close()
	}
}

// finish ends it: done, its answer closed.
func (s *Stream[T]) finish() {
	s.drop()
	s.mu.Lock()
	s.done = true
	s.mu.Unlock()
	s.cancel()
}

func (s *Stream[T]) isStopped() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.stopped
}

// sleep waits wait, or less if ctx ends first (then false).
func (s *Stream[T]) sleep(wait time.Duration) bool {
	if wait <= 0 {
		return true
	}
	timer := time.NewTimer(wait)
	defer timer.Stop()
	select {
	case <-timer.C:
		return true
	case <-s.ctx.Done():
		return false
	}
}

// longer is the wait after wait: the first, then doubled up to the most.
func (s *Stream[T]) longer(wait time.Duration) time.Duration {
	if wait <= 0 {
		return s.first
	}
	return min(wait*2, s.most)
}

// retryable reports whether a failed (re)connect is worth another after a
// wait: no answer (a network error), or a 5xx or 429 answer.
func retryable(err error) bool {
	var answer *APIError
	if !errors.As(err, &answer) {
		return true
	}
	return answer.Status == 0 || answer.Status >= 500 || answer.Status == http.StatusTooManyRequests
}

// Open opens request with s as a Stream, its events decoded as T: the
// first answer opened here, its error returned.
func Open[T any, P decoder[T]](ctx context.Context, s Streamer, request Request) (*Stream[T], error) {
	ctx, cancel := context.WithCancel(ctx)
	events, err := s.Open(ctx, request, "")
	if err != nil {
		cancel()
		return nil, err
	}
	decode := func(raw RawEvent) (T, bool, error) {
		var event T
		ok, err := P(&event).decode(raw)
		return event, ok, err
	}
	first, most := 500*time.Millisecond, 8*time.Second
	if backoff, ok := s.(interface {
		streamBackoff() (time.Duration, time.Duration)
	}); ok {
		first, most = backoff.streamBackoff()
	}
	return &Stream[T]{
		ctx: ctx, cancel: cancel, streamer: s, request: request, decode: decode,
		first: first, most: most, events: events,
	}, nil
}

func (e *RawEvent) decode(raw RawEvent) (bool, error) {
	*e = raw
	return true, nil
}

type decoder[T any] interface {
	*T
	decode(raw RawEvent) (bool, error)
}

// jsonValue is any JSON value, kept as sent.
type jsonValue = json.RawMessage

// text is v as query or path text.
func text(v any) string {
	if s, ok := v.(string); ok {
		return s
	}
	return fmt.Sprint(v)
}

// decodeData decodes raw's data into v.
func decodeData(raw RawEvent, v any) error {
	return json.Unmarshal([]byte(raw.Data), v)
}

// encodeJSON is v as JSON.
func encodeJSON(v any) ([]byte, error) {
	return json.Marshal(v)
}

// decodeStrict reports whether data decodes into v with no field v lacks.
func decodeStrict(data []byte, v any) bool {
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	return decoder.Decode(v) == nil
}

// noVariant is the error of a union no variant of fits.
func noVariant(union string) error {
	return errors.New("cligen: no variant of " + union + " fits")
}
