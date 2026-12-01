// Hand-written: sessions as `HttpClient` middleware. A `SessionStore` holds
// the session `session` sends:
// `client.use(totp(store)).use(session(store)).use(renew(store))`;
// a fixed token is `client.use(token(t))`. The caller puts it
// there: a login's (`store.session = Session.parse(issued.token)`), or one a
// key signs (`store.session = await secret.issue({ scopes, ttl })`).

import type { Middleware, Sent } from "./client";
import { ApiError, Reason } from "./error";
import { sessionCreateOperation } from "./operations";
import { Session } from "./session";

/** The headers the middleware read and send. */
export const Header = {
  /** On an answer: the renewed session (a JWT) to send from now. */
  Session: "X-Session",
  /** On a request: the two-factor code the server asked for (`totp_required`). */
  Totp: "X-Totp",
} as const;

/** `SessionStore`'s options. */
export interface SessionStoreOptions {
  /** The session to send (a JWT from a login, or from a backend). */
  session?: Session;
  /** Called with each new session, and `undefined` once it is dropped (a 401 for it). */
  onSession?: (session: Session | undefined) => void;
  /**
   * Asks for the two-factor code a 401 `totp_required` wants (`error` that
   * 401, or the `wrong_credentials` a wrong code got); `undefined`: cancelled,
   * the 401 thrown. Without it, that 401 is thrown.
   */
  totp?: (sent: Sent, error: ApiError) => Promise<string | undefined>;
}

/** The session the middleware send and drop. */
export class SessionStore {
  #session: Session | undefined;
  readonly #options: SessionStoreOptions;

  constructor(options: SessionStoreOptions = {}) {
    this.#session = options.session;
    this.#options = options;
  }

  /** The session sent; setting it calls `onSession`. */
  get session(): Session | undefined {
    return this.#session;
  }

  set session(session: Session | undefined) {
    this.#session = session;
    this.#options.onSession?.(session);
  }

  /** The code `options.totp` gives, if set. */
  totp(sent: Sent, error: ApiError): Promise<string | undefined> {
    return this.#options.totp?.(sent, error) ?? Promise.resolve(undefined);
  }
}

/** Sends `Authorization: Bearer token`: a fixed token, nothing else. */
export function token(token: string): Middleware {
  return {
    before(sent) {
      sent.headers.set("Authorization", `Bearer ${token}`);
    },
  };
}

/**
 * Sends the store's session as `Authorization: Bearer …` (none for a
 * login); a 401 for it drops it, but one about a two-factor code (`totp_required`, or any 401 to a
 * request that sent `X-Totp`: `totp`'s).
 */
export function session(store: SessionStore): Middleware {
  return {
    before(sent) {
      if (sent.operation.id === sessionCreateOperation.id) return;
      const current = store.session;
      if (current) sent.headers.set("Authorization", `Bearer ${current.token}`);
    },
    async after(sent, response) {
      if (response.status !== 401 || !sent.headers.has("Authorization")) return;
      if (sent.headers.has(Header.Totp)) return;
      const { reason } = await ApiError.fromResponse(response.clone());
      if (reason === Reason.TotpRequired) return;
      store.session = undefined;
    },
  };
}

/**
 * A 401 `totp_required` (or `wrong_credentials` for a sent `X-Totp`) asks
 * `store.totp` for the code and retries with `X-Totp`; cancelled, the 401
 * stands. Use it before `session`, so `session` sees the retried answer.
 */
export function totp(store: SessionStore): Middleware {
  return {
    async after(sent, response, retry) {
      if (response.status !== 401) return;
      const error = await ApiError.fromResponse(response.clone());
      const asks = sent.headers.has(Header.Totp)
        ? error.reason === Reason.WrongCredentials
        : error.reason === Reason.TotpRequired;
      if (!asks) return;
      const code = await store.totp(sent, error);
      if (code === undefined) return;
      sent.headers.set(Header.Totp, code);
      return retry(sent);
    },
  };
}

/** An answer's `X-Session` (a renewed session) becomes the store's session. */
export function renew(store: SessionStore): Middleware {
  return {
    after(_sent, response) {
      const renewed = response.headers.get(Header.Session);
      if (renewed) store.session = Session.parse(renewed);
    },
  };
}
