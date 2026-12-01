<?php

declare(strict_types=1);

namespace Hashinbox;

use Closure;

/**
 * Hand-written: what an `HttpClient` runs around each request: every
 * `before` in the order `use` added them (to edit the headers, or refuse it
 * by throwing), then the request, then every `after` in that order, each
 * handed the reply the one before returned (to inspect it, keep what it
 * says, or replace it: null keeps it). `$retry($sent)` sends `$sent` (edited
 * or not) through the whole chain again and returns its final reply; a
 * middleware that retries guards against its own loops.
 *
 * Sessions: `$client->use(Middleware::totp($store))->use(Middleware::session($store))->use(Middleware::renew($store))`;
 * a fixed token: `$client->use(Middleware::token($t))`.
 */
final readonly class Middleware
{
    /**
     * @param (Closure(Sent): void)|null $before
     * @param (Closure(Sent, Reply, Closure(Sent): Reply): ?Reply)|null $after
     */
    public function __construct(
        public ?Closure $before = null,
        public ?Closure $after = null,
    ) {}

    /**
     * Sends `Authorization: Bearer $token`: a fixed token, nothing else.
     */
    public static function token(string $token): self
    {
        return new self(before: static function (Sent $sent) use ($token): void {
            $sent->headers['Authorization'] = "Bearer {$token}";
        });
    }

    /**
     * Sends the store's session as `Authorization: Bearer …` (none for a
     * login); a 401 for it drops it, but one about a two-factor code
     * (`totp_required`, or any 401 to a request that sent `X-Totp`: `totp`'s).
     */
    public static function session(SessionStore $store): self
    {
        return new self(
            before: static function (Sent $sent) use ($store): void {
                $current = $store->session();
                if ($sent->request->operation()->id !== SESSION_CREATE->id && $current !== null) {
                    $sent->headers['Authorization'] = "Bearer {$current->token}";
                }
            },
            after: static function (Sent $sent, Reply $reply) use ($store): ?Reply {
                if ($reply->status !== 401 || !isset($sent->headers['Authorization']) || isset($sent->headers[Header::Totp])) {
                    return null;
                }
                if (ApiError::fromReply($reply)->reason !== Reason::TotpRequired) {
                    $store->setSession(null);
                }
                return null;
            },
        );
    }

    /**
     * A 401 `totp_required` (or `wrong_credentials` for a sent `X-Totp`) asks
     * `$store->totp` for the code and retries with `X-Totp`; cancelled, the
     * 401 stands. Use it before `session`, so `session` sees the retried
     * answer.
     */
    public static function totp(SessionStore $store): self
    {
        return new self(after: static function (Sent $sent, Reply $reply, Closure $retry) use ($store): ?Reply {
            if ($reply->status !== 401) {
                return null;
            }
            $error = ApiError::fromReply($reply);
            $asks = isset($sent->headers[Header::Totp])
                ? $error->reason === Reason::WrongCredentials
                : $error->reason === Reason::TotpRequired;
            $code = $asks ? $store->totp($sent, $error) : null;
            if ($code === null) {
                return null;
            }
            $sent->headers[Header::Totp] = $code;
            return $retry($sent);
        });
    }

    /**
     * An answer's `X-Session` (a renewed session) becomes the store's session.
     */
    public static function renew(SessionStore $store): self
    {
        return new self(after: static function (Sent $sent, Reply $reply) use ($store): ?Reply {
            $renewed = $reply->header(Header::Session);
            if ($renewed !== null && $renewed !== '') {
                $store->setSession(Session::parse($renewed));
            }
            return null;
        });
    }
}
