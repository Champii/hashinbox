<?php

declare(strict_types=1);

namespace Hashinbox;

use Closure;

/**
 * Hand-written: the session the middleware send and drop. The caller puts it
 * there: a login's (`setSession(Session::parse($issued->token))`), or one a
 * key signs (`setSession($secret->issue(...))`).
 */
final class SessionStore
{
    /**
     * @param ?Session $session The session to send (a JWT from a login, or from a backend).
     * @param (Closure(?Session): void)|null $onSession Called with each new
     *     session, and null once it is dropped (a 401 for it).
     * @param (Closure(Sent, ApiError): ?string)|null $totp Asks for the
     *     two-factor code a 401 `totp_required` wants (`$error` that 401, or
     *     the `wrong_credentials` a wrong code got); null: cancelled, the 401
     *     thrown. Without it, that 401 is thrown.
     */
    public function __construct(
        private ?Session $session = null,
        private readonly ?Closure $onSession = null,
        private readonly ?Closure $totp = null,
    ) {}

    /**
     * The session sent.
     */
    public function session(): ?Session
    {
        return $this->session;
    }

    /**
     * Sets the session sent, and calls `onSession`.
     */
    public function setSession(?Session $session): void
    {
        $this->session = $session;
        if ($this->onSession !== null) {
            ($this->onSession)($session);
        }
    }

    /**
     * The code `totp` gives, if set.
     */
    public function totp(Sent $sent, ApiError $error): ?string
    {
        return $this->totp === null ? null : ($this->totp)($sent, $error);
    }
}
