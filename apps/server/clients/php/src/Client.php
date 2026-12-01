<?php

declare(strict_types=1);

namespace Hashinbox;

use Closure;

/**
 * Hand-written: what every generated operation (`Operations.php`) calls:
 * `HttpClient`, or a fake in tests. cligen (via `apps/server/build.rs`) writes
 * `Models.php` and `Operations.php` beside this; it never touches this file.
 */
interface Client
{
    /**
     * `$request` sent: its 2xx body decoded (objects as arrays; null when
     * empty).
     *
     * @throws ApiError any failure: a non-2xx answer, the transport's, a body
     *     that is not JSON
     */
    public function send(Request $request): mixed;

    /**
     * `$request`'s server-sent events, as read, or each as `$decode` makes it
     * (null: skipped): a handle reconnecting across the server's windows
     * until `stop()` (see `Stream`); sent on the first iteration.
     *
     * @template T
     * @param (Closure(RawEvent): (T|null))|null $decode
     * @return ($decode is null ? Stream<RawEvent> : Stream<T>)
     */
    public function open(Request $request, ?Closure $decode = null): Stream;
}
