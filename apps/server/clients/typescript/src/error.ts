// Hand-written: the API's error, what every failure becomes.

import type * as models from "./models";

/** The reasons an `ApiError` names, as the server's `error::reason`: what a client acts on. */
export const Reason = {
  /** A login's email, password or code is wrong (401). */
  WrongCredentials: "wrong_credentials",
  /** The password was right; the two-factor code is needed (401). */
  TotpRequired: "totp_required",
  /** The session is no longer accepted: log in again (401). */
  SessionExpired: "session_expired",
  /** A scope is missing; details' metadata `scope` names it (403). */
  MissingScope: "missing_scope",
} as const;
export type Reason = (typeof Reason)[keyof typeof Reason];

/** Every `Kind`, to check an answer's. */
const KINDS: Record<models.Kind, true> = {
  cancelled: true,
  unknown: true,
  invalid_argument: true,
  deadline_exceeded: true,
  not_found: true,
  already_exists: true,
  permission_denied: true,
  resource_exhausted: true,
  failed_precondition: true,
  aborted: true,
  out_of_range: true,
  unimplemented: true,
  internal: true,
  unavailable: true,
  data_loss: true,
  unauthenticated: true,
};

/** How many characters (code points) of an answer's text an `ApiError` keeps. */
const KEPT = 1024;

/** `body` when it is the API's error (`Error`): a known kind, a message, a
 * string reason if set, `details` of that shape if set; nulls left out. */
function errorOf(body: unknown): models.Error | undefined {
  if (!isObject(body)) return undefined;
  const { kind, message, reason = null, details = null } = body;
  if (typeof kind !== "string" || !Object.hasOwn(KINDS, kind)) return undefined;
  if (typeof message !== "string") return undefined;
  if (reason !== null && typeof reason !== "string") return undefined;
  const parsed = details === null ? {} : detailsOf(details);
  if (!parsed) return undefined;
  return {
    kind: kind as models.Kind,
    message,
    ...(reason === null ? {} : { reason }),
    details: parsed,
  };
}

/** `value` when it is `Details`: `fields` of a string field and message,
 * `metadata` of strings; nulls left out. */
function detailsOf(value: unknown): models.Details | undefined {
  if (!isObject(value)) return undefined;
  const { fields = null, metadata = null } = value;
  const field = (f: unknown) =>
    isObject(f) && typeof f.field === "string" && typeof f.message === "string";
  if (fields !== null && !(Array.isArray(fields) && fields.every(field)))
    return undefined;
  if (
    metadata !== null &&
    !(
      isObject(metadata) &&
      Object.values(metadata).every((v) => typeof v === "string")
    )
  )
    return undefined;
  return {
    ...(fields === null
      ? {}
      : {
          fields: (fields as models.Field[]).map(({ field, message }) => ({
            field,
            message,
          })),
        }),
    ...(metadata === null
      ? {}
      : { metadata: metadata as Record<string, string> }),
  };
}

/** Whether `value` is a JSON object. */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** The kind of an answer of `status` whose body is not the API's error. */
function kindOf(status: number): models.Kind {
  switch (status) {
    case 400:
      return "invalid_argument";
    case 401:
      return "unauthenticated";
    case 403:
      return "permission_denied";
    case 404:
      return "not_found";
    case 409:
      return "already_exists";
    case 422:
      return "failed_precondition";
    case 429:
      return "resource_exhausted";
    case 499:
      return "cancelled";
    case 501:
      return "unimplemented";
    case 503:
      return "unavailable";
    case 504:
      return "deadline_exceeded";
  }
  if (status >= 500) return "unavailable";
  if (status >= 400) return "invalid_argument";
  return "unknown";
}

/** An `ApiError`'s fields: `kind` `unavailable`, `status` 0, `details` empty unless set. */
export interface ApiErrorInit {
  kind?: models.Kind;
  message: string;
  /** What a client acts on: one of `Reason`. */
  reason?: string;
  /** The fields that failed their check, and the reason's metadata. */
  details?: models.Details;
  /** The answer's status; 0 when none came. */
  status?: number;
  cause?: unknown;
}

/**
 * Any failure as one error, the API's: `kind`, `message`, `reason`,
 * `details`, and the answer's `status` (0 when none came). A plain value;
 * `fromResponse` reads one from an answer, `wrap` turns anything into one.
 */
export class ApiError extends Error {
  readonly status: number;
  readonly kind: models.Kind;
  /** What a client acts on: one of `Reason`. */
  readonly reason: string | undefined;
  /** The fields that failed their check, and the reason's metadata. */
  readonly details: models.Details;

  constructor({
    kind = "unavailable",
    message,
    reason,
    details = {},
    status = 0,
    cause,
  }: ApiErrorInit) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = "ApiError";
    this.status = status;
    this.kind = kind;
    this.reason = reason;
    this.details = details;
  }

  /**
   * The error of a non-2xx `response`, its body read: in the API's error
   * shape that error, with its status; any other body (an HTML 502 from a
   * proxy, an empty body, other JSON, as `health_get`'s 503 `Report`) the
   * kind of its status, its text's first 1024 characters as
   * `details.metadata.response`.
   */
  static async fromResponse(response: Response): Promise<ApiError> {
    const { status } = response;
    const text = await response.text();
    let body: unknown;
    try {
      body = JSON.parse(text);
    } catch {
      body = undefined;
    }
    const parsed = errorOf(body);
    if (parsed) return new ApiError({ ...parsed, status });
    return new ApiError({
      kind: kindOf(status),
      message: `could not parse the response (HTTP ${status})`,
      details: {
        metadata: { response: Array.from(text).slice(0, KEPT).join("") },
      },
      status,
    });
  }

  /** `error` as an `ApiError`: itself when it is one; else `kind`, its message, `error` as `cause`. */
  static wrap(error: unknown, kind: models.Kind = "unknown"): ApiError {
    if (error instanceof ApiError) return error;
    return new ApiError({
      kind,
      message: error instanceof Error ? error.message : String(error),
      cause: error,
    });
  }

  /** `fn`'s value, or what it threw as an `ApiError`. */
  static try<T>(fn: () => T): [T, undefined] | [undefined, ApiError] {
    try {
      return [fn(), undefined];
    } catch (error) {
      return [undefined, ApiError.wrap(error)];
    }
  }

  /** `fn`'s value once it settles, or what it threw as an `ApiError`. */
  static async tryAsync<T>(
    fn: () => Promise<T>,
  ): Promise<[T, undefined] | [undefined, ApiError]> {
    try {
      return [await fn(), undefined];
    } catch (error) {
      return [undefined, ApiError.wrap(error)];
    }
  }
}
