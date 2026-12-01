<?php

declare(strict_types=1);

namespace Hashinbox;

use Closure;
use Exception;
use RuntimeException;

/**
 * Hand-written: the hashinbox API over a `Transport` (ext-curl by default),
 * the `Client` of every generated operation. Only the HTTP: sessions are
 * middleware (`use`): see `Middleware::session`, `::totp`, `::renew`,
 * `::token`.
 *
 * - `$timeout`: seconds a call may take (a stream: to connect).
 * - `$headers`: sent with every request.
 * - `$backoff`, `$backoffMax`: seconds a stream waits before reconnecting
 *   after an error, doubling from the first up to the second.
 *
 * PHP blocks: a call runs every hook of every attempt before it returns, and
 * cannot be cancelled from outside (a stream: `stop()`).
 */
final class HttpClient implements Client
{
    private readonly string $baseUrl;

    private readonly Transport $transport;

    /** @var list<Middleware> */
    private array $middleware = [];

    /**
     * @param array<string, string> $headers
     */
    public function __construct(
        string $baseUrl = '',
        private readonly float $timeout = 30.0,
        private readonly array $headers = [],
        ?Transport $transport = null,
        private readonly float $backoff = 0.5,
        private readonly float $backoffMax = 8.0,
    ) {
        $this->baseUrl = rtrim($baseUrl, '/');
        $this->transport = $transport ?? new CurlTransport();
    }

    /**
     * Adds `$middleware` after those added before.
     */
    public function use(Middleware $middleware): self
    {
        $this->middleware[] = $middleware;
        return $this;
    }

    public function send(Request $request): mixed
    {
        try {
            $body = $this->exchange($this->prepare($request))->body();
            return $body === '' ? null : Json::decode($body);
        } catch (Exception $error) {
            throw ApiError::wrap($error);
        }
    }

    /**
     * A stream's reads wait as long as it takes; each connect runs the
     * middleware.
     */
    public function open(Request $request, ?Closure $decode = null): Stream
    {
        $connect = fn(?string $cursor): Reply => $this->exchange($this->prepare($request, $cursor, stream: true));
        if ($decode === null) {
            return new Stream($connect, static fn(RawEvent $raw): RawEvent => $raw, $this->backoff, $this->backoffMax);
        }
        return new Stream($connect, $decode, $this->backoff, $this->backoffMax);
    }

    /**
     * `$request`'s server-sent events, their data decoded from JSON: a handle,
     * as `open`'s.
     *
     * @return Stream<Event<mixed>>
     */
    public function stream(Request $request): Stream
    {
        return $this->open($request, static fn(RawEvent $raw): Event => new Event($raw->event, Json::decode($raw->data), $raw->id));
    }

    /**
     * `$request` as a request, middleware not run yet: its path filled (each
     * parameter URL-escaped), its query (`$cursor` over its own), its JSON
     * body.
     */
    private function prepare(Request $request, ?string $cursor = null, bool $stream = false): Sent
    {
        $operation = $request->operation();
        $url = $this->baseUrl . Scope::fill($operation->path, $request->params(), rawurlencode(...));
        $query = $request->query();
        if ($cursor !== null) {
            $query = array_values(array_filter($query, static fn(array $pair): bool => $pair[0] !== 'cursor'));
            $query[] = ['cursor', $cursor];
        }
        $pairs = array_map(
            static fn(array $pair): string => rawurlencode($pair[0]) . '=' . rawurlencode($pair[1]),
            $query,
        );
        if ($pairs !== []) {
            $url .= '?' . implode('&', $pairs);
        }
        $headers = $this->headers;
        $headers['Accept'] = $stream ? 'text/event-stream' : 'application/json';
        $content = $request->content();
        if ($content !== null) {
            $headers['Content-Type'] = 'application/json';
        }
        return new Sent($request, $url, $headers, $content, $stream);
    }

    /**
     * `$sent` through the middleware: the 2xx reply.
     *
     * @throws ApiError a non-2xx answer, or the transport's failure
     */
    private function exchange(Sent $sent): Reply
    {
        $reply = $this->attempt($sent);
        if (!$reply->ok()) {
            throw ApiError::fromReply($reply);
        }
        return $reply;
    }

    /**
     * One attempt of `$sent`: every `before`, the request, every `after`.
     */
    private function attempt(Sent $sent): Reply
    {
        foreach ($this->middleware as $middleware) {
            if ($middleware->before !== null) {
                ($middleware->before)($sent);
            }
        }
        try {
            $reply = $this->transport->open($sent->request->operation()->method, $sent->url, $sent->headers, $sent->body, $this->timeout, $sent->stream);
            if (!$sent->stream) {
                // Read now: the timeout bounds it, and a failure is the transport's.
                $reply->body();
            }
        } catch (RuntimeException $error) {
            throw ApiError::wrap($error, $error->getCode() === CURLE_OPERATION_TIMEDOUT ? Kind::DeadlineExceeded : Kind::Unavailable);
        }
        $retry = fn(Sent $again): Reply => $this->attempt($again);
        foreach ($this->middleware as $middleware) {
            if ($middleware->after !== null) {
                $reply = ($middleware->after)($sent, $reply, $retry) ?? $reply;
            }
        }
        return $reply;
    }
}
