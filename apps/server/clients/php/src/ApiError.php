<?php

declare(strict_types=1);

namespace Hashinbox;

use JsonException;
use RuntimeException;
use Stringable;
use Throwable;
use UnexpectedValueException;

/**
 * Hand-written: any failure as the API's error: its kind, message
 * (`getMessage()`), reason (what a client acts on, one of `Reason`'s),
 * details, and the answer's status (0 when none came). A plain value;
 * `fromReply` reads one from an answer, `wrap` turns anything into one.
 */
final class ApiError extends RuntimeException
{
    /**
     * @param Details $details The fields that failed their check, and the
     *     reason's metadata.
     */
    public function __construct(
        string $message,
        public readonly Kind $kind = Kind::Unavailable,
        public readonly ?string $reason = null,
        public readonly Details $details = new Details(),
        public readonly int $status = 0,
        ?Throwable $previous = null,
    ) {
        parent::__construct($message, 0, $previous);
    }

    /**
     * The error of a non-2xx `$reply`, its body read: in the API's error shape
     * (a kind it knows, a message) that error, with its status; any other
     * body (HTML, empty, other JSON, as `healthGet`'s 503 `Report`) the kind
     * of its status, its body's first 1024 characters as
     * `details->metadata['response']`.
     */
    public static function fromReply(Reply $reply): self
    {
        return self::answer($reply->status, $reply->body());
    }

    /**
     * `$error` as an API error: itself when it is one; else `$kind`, its
     * message, itself as previous (anything not thrown: as a string).
     */
    public static function wrap(mixed $error, Kind $kind = Kind::Unknown): self
    {
        if ($error instanceof self) {
            return $error;
        }
        if ($error instanceof Throwable) {
            return new self($error->getMessage(), kind: $kind, previous: $error);
        }
        return new self(is_scalar($error) || $error instanceof Stringable ? (string) $error : get_debug_type($error), kind: $kind);
    }

    /**
     * The error a `$status` answer with body `$text` is.
     */
    private static function answer(int $status, string $text): self
    {
        try {
            $body = Json::decode($text);
        } catch (JsonException) {
            $body = null;
        }
        $error = is_array($body) ? $body : [];
        $kind = is_string($error['kind'] ?? null) ? Kind::tryFrom($error['kind']) : null;
        $message = $error['message'] ?? null;
        $reason = $error['reason'] ?? null;
        try {
            $details = isset($error['details']) ? Details::fromJson(Json::object($error['details'])) : new Details();
        } catch (UnexpectedValueException) {
            $details = null;
        }
        if ($kind === null || !is_string($message) || ($reason !== null && !is_string($reason)) || $details === null) {
            return new self(
                "could not parse the response (HTTP {$status})",
                kind: self::statusKind($status),
                details: new Details(metadata: ['response' => mb_substr($text, 0, 1024)]),
                status: $status,
            );
        }
        return new self(
            $message,
            kind: $kind,
            reason: $reason,
            details: $details,
            status: $status,
        );
    }

    /**
     * The kind of a `$status` answer whose body is not the API's error:
     * other 5xx `Unavailable`, other 4xx `InvalidArgument`.
     */
    private static function statusKind(int $status): Kind
    {
        return match (true) {
            $status === 400 => Kind::InvalidArgument,
            $status === 401 => Kind::Unauthenticated,
            $status === 403 => Kind::PermissionDenied,
            $status === 404 => Kind::NotFound,
            $status === 409 => Kind::AlreadyExists,
            $status === 422 => Kind::FailedPrecondition,
            $status === 429 => Kind::ResourceExhausted,
            $status === 499 => Kind::Cancelled,
            $status === 501 => Kind::Unimplemented,
            $status === 503 => Kind::Unavailable,
            $status === 504 => Kind::DeadlineExceeded,
            $status >= 500 => Kind::Unavailable,
            $status >= 400 => Kind::InvalidArgument,
            default => Kind::Unknown,
        };
    }
}
