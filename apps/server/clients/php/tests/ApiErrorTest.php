<?php

declare(strict_types=1);

namespace Hashinbox\Tests;

use Generator;
use Hashinbox\ApiError;
use Hashinbox\Json;
use Hashinbox\Kind;
use Hashinbox\Reason;
use Hashinbox\Reply;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;
use RuntimeException;

final class ApiErrorTest extends TestCase
{
    public function testWrapKeepsAnApiErrorAsIs(): void
    {
        $error = new ApiError('code', Kind::Unauthenticated, Reason::TotpRequired, status: 401);
        self::assertSame($error, ApiError::wrap($error));
        self::assertSame(Reason::TotpRequired, ApiError::wrap($error, Kind::Internal)->reason);
    }

    public function testAMadeErrorIsUnavailableUnlessSet(): void
    {
        $error = new ApiError('made');
        self::assertSame([0, Kind::Unavailable, null, null], [$error->status, $error->kind, $error->reason, $error->details->metadata]);
    }

    public function testWrapMakesAnythingElseItsKindWithItAsPrevious(): void
    {
        $failure = new RuntimeException('curl: refused');
        $error = ApiError::wrap($failure);
        self::assertSame([0, Kind::Unknown, null, 'curl: refused'], [$error->status, $error->kind, $error->reason, $error->getMessage()]);
        self::assertSame($failure, $error->getPrevious());
        self::assertSame(Kind::Unavailable, ApiError::wrap($failure, Kind::Unavailable)->kind);
        $odd = ApiError::wrap('odd');
        self::assertSame([0, Kind::Unknown, null, 'odd', null], [$odd->status, $odd->kind, $odd->reason, $odd->getMessage(), $odd->getPrevious()]);
    }

    /**
     * @return list<array{array<string, mixed>}>
     */
    public static function answers(): array
    {
        return Golden::cases('error.json', 'answers');
    }

    /**
     * @param array<string, mixed> $case
     */
    #[DataProvider('answers')]
    public function testAnAnswerReadsAsTheGoldenError(array $case): void
    {
        $error = ApiError::fromReply(self::reply(Json::int($case['status']), Json::string($case['body'])));
        $got = [
            'details' => $error->details->toJson(),
            'kind' => $error->kind->value,
            'message' => $error->getMessage(),
            'reason' => $error->reason,
            'status' => $error->status,
        ];
        self::assertEquals($case['error'], Json::decode(Json::dump($got)));
    }

    private static function reply(int $status, string $text): Reply
    {
        $chunks = (static function () use ($text): Generator {
            yield $text;
        })();
        return new Reply($status, $chunks);
    }
}
