<?php

declare(strict_types=1);

namespace Hashinbox;

/**
 * Hand-written: a request about to be sent, as middleware sees and edits it.
 */
final class Sent
{
    /**
     * @param Request $request The operation's request: its operation, path, query and body.
     * @param array<string, string> $headers By name, as set.
     * @param ?string $body The JSON body; null when none.
     * @param bool $stream Whether it opens a stream (`text/event-stream`).
     */
    public function __construct(
        public readonly Request $request,
        public string $url,
        public array $headers,
        public ?string $body,
        public readonly bool $stream = false,
    ) {}
}
