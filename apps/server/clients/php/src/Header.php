<?php

declare(strict_types=1);

namespace Hashinbox;

/**
 * Hand-written: the headers the middleware read and send.
 */
final class Header
{
    /** On an answer: the renewed session (a JWT) to send from now. */
    public const Session = 'X-Session';

    /** On a request: the two-factor code the server asked for (`totp_required`). */
    public const Totp = 'X-Totp';
}
