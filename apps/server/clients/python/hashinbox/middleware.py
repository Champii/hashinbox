"""Hand-written: sessions as `HttpClient` middleware. A `SessionStore` holds
the session `session` sends:
`client.use(totp(store)).use(session(store)).use(renew(store))`; a fixed
token is `client.use(token(t))`. The caller puts it there: a login's
(`store.session = Session.parse(issued.token)`), or one a key signs
(`store.session = secret.issue(scopes, ttl=...)`)."""

from __future__ import annotations

from collections.abc import Awaitable, Callable

import httpx

from .client import Middleware, Retry, Sent
from .error import ApiError, Reason
from .operations import SESSION_CREATE
from .session import Session

__all__ = [
    "Header",
    "SessionStore",
    "renew",
    "session",
    "token",
    "totp",
]


class Header:
    """The headers the middleware read and send."""

    # On an answer: the renewed session (a JWT) to send from now.
    SESSION = "X-Session"
    # On a request: the two-factor code the server asked for
    # (`totp_required`).
    TOTP = "X-Totp"


class SessionStore:
    """The session the middleware send and drop.

    - `session`: the session to send (a JWT from a login, or from a
      backend).
    - `on_session`: called with each new session, and None once it is
      dropped (a 401 for it).
    - `totp`: asks for the two-factor code a 401 `totp_required` wants
      (`error` that 401, or the `wrong_credentials` a wrong code got); None:
      cancelled, the 401 raised. Without it, that 401 is raised.
    """

    def __init__(
        self,
        *,
        session: Session | None = None,
        on_session: Callable[[Session | None], None] | None = None,
        totp: Callable[[Sent, ApiError], Awaitable[str | None]] | None = None,
    ) -> None:
        self._session = session
        self._on_session = on_session
        self._totp = totp

    @property
    def session(self) -> Session | None:
        """The session sent; setting it calls `on_session`."""
        return self._session

    @session.setter
    def session(self, session: Session | None) -> None:
        self._session = session
        if self._on_session is not None:
            self._on_session(session)

    async def totp(self, sent: Sent, error: ApiError) -> str | None:
        """The code the `totp` callback gives, if set."""
        if self._totp is None:
            return None
        return await self._totp(sent, error)


class _Token(Middleware):
    def __init__(self, token: str) -> None:
        self._token = token

    async def before(self, sent: Sent) -> None:
        sent.headers["Authorization"] = f"Bearer {self._token}"


def token(token: str) -> Middleware:
    """Sends `Authorization: Bearer token`: a fixed token, nothing else."""
    return _Token(token)


class _Session(Middleware):
    def __init__(self, store: SessionStore) -> None:
        self._store = store

    async def before(self, sent: Sent) -> None:
        current = self._store.session
        if sent.operation.id != SESSION_CREATE.id and current is not None:
            sent.headers["Authorization"] = f"Bearer {current.token}"

    async def after(
        self, sent: Sent, response: httpx.Response, retry: Retry
    ) -> httpx.Response | None:
        if response.status_code != 401 or "Authorization" not in sent.headers:
            return None
        if Header.TOTP in sent.headers:
            return None
        error = await ApiError.from_response(response)
        if error.reason != Reason.TOTP_REQUIRED:
            self._store.session = None
        return None


def session(store: SessionStore) -> Middleware:
    """Sends the store's session as `Authorization: Bearer …` (none for a
    login); a 401 for it drops it, but one about a two-factor code
    (`totp_required`, or any 401 to a request that sent `X-Totp`: `totp`'s)."""
    return _Session(store)


class _Totp(Middleware):
    def __init__(self, store: SessionStore) -> None:
        self._store = store

    async def after(
        self, sent: Sent, response: httpx.Response, retry: Retry
    ) -> httpx.Response | None:
        if response.status_code != 401:
            return None
        error = await ApiError.from_response(response)
        asked = (
            Reason.WRONG_CREDENTIALS
            if Header.TOTP in sent.headers
            else Reason.TOTP_REQUIRED
        )
        if error.reason != asked:
            return None
        code = await self._store.totp(sent, error)
        if code is None:
            return None
        sent.headers[Header.TOTP] = code
        return await retry(sent)


def totp(store: SessionStore) -> Middleware:
    """A 401 `totp_required` (or `wrong_credentials` for a sent `X-Totp`)
    asks `store.totp` for the code and retries with `X-Totp`; cancelled, the
    401 stands. Use it before `session`, so `session` sees the retried
    answer."""
    return _Totp(store)


class _Renew(Middleware):
    def __init__(self, store: SessionStore) -> None:
        self._store = store

    async def after(
        self, sent: Sent, response: httpx.Response, retry: Retry
    ) -> httpx.Response | None:
        renewed = response.headers.get(Header.SESSION)
        if renewed:
            self._store.session = Session.parse(renewed)
        return None


def renew(store: SessionStore) -> Middleware:
    """An answer's `X-Session` (a renewed session) becomes the store's
    session."""
    return _Renew(store)
