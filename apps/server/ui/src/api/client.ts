// The API: one HttpClient (@hashinbox/client) for the whole app. Pages
// call its generated operations (`walletGet(api, { id })`) and take their
// types from its models; it sends the session `useSession` holds.
import { HttpClient, renew, session, SessionStore, totp } from '@hashinbox/client';
import { settings } from '@/settings';
import { useSession } from '@/store/session';
import { askTotp } from '@/store/totp';

export { ApiError, Reason } from '@hashinbox/client';

const kept = useSession.getState().session;

/** The session `api` sends: the store's. */
const store = new SessionStore({
  ...(kept && { session: kept }),
  // A renewed one (`X-Session`) is kept; one `session` dropped (a 401 for it)
  // while this tab still held it is gone.
  onSession: (session) => {
    const state = useSession.getState();
    if (session && state.session !== session) state.setSession(session);
    if (!session && state.session) state.logout(true);
  },
  totp: (_sent, error) => askTotp(error),
});

export const api = new HttpClient(settings.apiBase)
  .use(totp(store))
  .use(session(store))
  .use(renew(store));

// The store's session is the one sent: a login or a logout there reaches here.
useSession.subscribe(({ session }) => {
  if (store.session !== session) store.session = session;
});

/** A key's id as its routes take it: without `hip/`. */
export function keyPath(id: string): string {
  return id.replace(/^hip\//, '');
}

const baseUrl = settings.apiBase;

// Raw requests, kept outside the SDK on purpose: the OpenAPI document (read
// with no session), and the docs console's arbitrary request (any method,
// path and body, any status an answer).

/** The server's own OpenAPI document; public, so it needs no token. */
export async function openapi(): Promise<unknown> {
  const response = await fetch(`${baseUrl}/openapi.json`, {
    headers: { Accept: 'application/json' },
  });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
  return response.json();
}

/** One request and its answer, whatever the status: the docs console's view. */
export interface Exchange {
  status: number;
  statusText: string;
  millis: number;
  contentType: string | null;
  body: string;
}

/**
 * Sends `method path` exactly as the docs console composed it, with this tab's
 * token when it holds one. Any status is an answer, not an error; only a
 * request that never reached the server throws.
 */
export async function exchange(method: string, path: string, body?: string): Promise<Exchange> {
  const headers = new Headers({ Accept: 'application/json' });
  if (body !== undefined) headers.set('Content-Type', 'application/json');
  if (store.session) headers.set('Authorization', `Bearer ${store.session.token}`);
  const started = performance.now();
  const response = await fetch(`${baseUrl}${path}`, {
    method: method.toUpperCase(),
    headers,
    ...(body === undefined ? {} : { body }),
  });
  const text = await response.text();
  return {
    status: response.status,
    statusText: response.statusText,
    millis: Math.round(performance.now() - started),
    contentType: response.headers.get('Content-Type'),
    body: text,
  };
}

/** The absolute URL of `path` on this server, for a copied command. */
export function address(path: string): string {
  return new URL(`${baseUrl}${path}`, window.location.href).toString();
}
