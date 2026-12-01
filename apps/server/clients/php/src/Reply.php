<?php

declare(strict_types=1);

namespace Hashinbox;

use Generator;

/**
 * Hand-written: a `Transport`'s answer: its status, its headers, and its body
 * chunk by chunk (read once; `body()` keeps it, so any may read it).
 */
final class Reply
{
    private ?string $text = null;

    /**
     * @param Generator<int, string, mixed, void> $chunks
     * @param array<string, string> $headers By lower-case name.
     */
    public function __construct(
        public readonly int $status,
        private readonly Generator $chunks,
        public readonly array $headers = [],
    ) {}

    public function ok(): bool
    {
        return $this->status >= 200 && $this->status < 300;
    }

    /**
     * The header `$name` (any case); null when absent.
     */
    public function header(string $name): ?string
    {
        return $this->headers[strtolower($name)] ?? null;
    }

    /**
     * @return Generator<int, string, mixed, void>
     */
    public function chunks(): Generator
    {
        if ($this->text !== null) {
            yield $this->text;
            return;
        }
        yield from $this->chunks;
    }

    /**
     * The whole body, read once and kept.
     */
    public function body(): string
    {
        if ($this->text === null) {
            $text = '';
            foreach ($this->chunks as $chunk) {
                $text .= $chunk;
            }
            $this->text = $text;
        }
        return $this->text;
    }
}
