// The dashboard's use: a login with its two-factor code when asked, the
// session kept in this tab (sessionStorage), and a lost session sending the
// user back to the login.
import {
  ApiError,
  renew,
  session,
  totp,
  HttpClient,
  Session,
  sessionCreate,
  sessionDelete,
  SessionStore,
  walletsList,
  walletsListOperation,
} from "../src/index";

const KEY = "hashinbox.session";

function stored(): Session | undefined {
  const token = sessionStorage.getItem(KEY);
  return token === null ? undefined : Session.parse(token);
}

const store = new SessionStore({
  session: stored(),
  onSession: (session) => {
    if (session) return sessionStorage.setItem(KEY, session.token);
    // Logged out, or a 401 for the session sent.
    sessionStorage.removeItem(KEY);
    location.assign("/login");
  },
});

export const api = new HttpClient("")
  .use(totp(store))
  .use(session(store))
  .use(renew(store));

/** Logs in (the store's `totp` asks for a code when needed); `"code"` when it was not given, `"wrong"` for bad details. */
export async function login(
  email: string,
  password: string,
): Promise<"ok" | "code" | "wrong"> {
  const [issued, error] = await ApiError.tryAsync(() =>
    sessionCreate(api, { body: { email, password } }),
  );
  if (issued) {
    store.session = Session.parse(issued.token);
    return "ok";
  }
  if (error.reason === "totp_required") return "code";
  if (error.reason === "wrong_credentials") return "wrong";
  throw error;
}

/** Logs out: the session is dropped even if the call fails. */
export async function logout(): Promise<void> {
  try {
    await sessionDelete(api, {});
  } finally {
    store.session = undefined;
  }
}

/** The wallet ids, when the session may list them. */
export async function walletIds(): Promise<string[]> {
  if (!store.session?.can(walletsListOperation)) return [];
  return (await walletsList(api)).wallets.map((wallet) => wallet.id);
}
