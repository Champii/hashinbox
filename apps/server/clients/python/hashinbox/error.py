"""Hand-written: `ApiError`, the API's error, what every failure becomes:
read from an answer (`from_response`) or wrapped (`wrap`)."""

from __future__ import annotations

import json
from typing import Any

import httpx

from .models import Details, Kind

__all__ = ["ApiError", "Reason"]


class Reason:
    """The fixed machine strings of `ApiError.reason`: what a client acts on."""

    # A login's email, password or two-factor code is wrong, or the current
    # password or the code of a two-factor change (401).
    WRONG_CREDENTIALS = "wrong_credentials"
    # The password was right and the user's two-factor code is needed: ask
    # it, send it as `X-Totp` (401).
    TOTP_REQUIRED = "totp_required"
    # A genuine session (or key) no longer accepted: expired, or invalidated
    # since it was issued (401). Log in again.
    SESSION_EXPIRED = "session_expired"
    # The caller lacks a scope; details' metadata `scope` names it (403).
    MISSING_SCOPE = "missing_scope"


class ApiError(Exception):
    """Any failure as the API's error: `kind`, `message`, `reason` (what a
    client acts on: `wrong_credentials`, `totp_required`,
    `session_expired`, `missing_scope`), `details` (the fields that failed
    their check, the reason's metadata), and the answer's `status` (0 when
    none came). A plain value; `from_response` reads one from an answer,
    `wrap` turns anything into one."""

    def __init__(
        self,
        message: str,
        *,
        kind: Kind = Kind.UNAVAILABLE,
        reason: str | None = None,
        details: Details | None = None,
        status: int = 0,
    ) -> None:
        super().__init__(message)
        self.status = status
        self.kind = kind
        self.message = message
        self.reason = reason
        self.details = details or Details()

    @classmethod
    async def from_response(cls, response: httpx.Response) -> ApiError:
        """The error of a non-2xx `response`, its body read: in the API's
        error shape that error, with its status; any other body (an HTML 502
        from a proxy, an empty body, other JSON, as `health_get`'s 503
        `Report`) the kind of its status (`_STATUS_KINDS`), its text's first
        1024 characters as `details.metadata["response"]`."""
        await response.aread()
        status, text = response.status_code, response.text
        try:
            body: Any = json.loads(text)
        except ValueError:
            body = None
        error = body if isinstance(body, dict) else {}
        kind, message = error.get("kind"), error.get("message")
        reason, details = error.get("reason"), error.get("details")
        if (
            kind not in list(Kind)
            or not isinstance(message, str)
            or not isinstance(reason, str | None)
            or not (details is None or _is_details(details))
        ):
            return cls(
                f"could not parse the response (HTTP {status})",
                kind=_status_kind(status),
                details=Details(metadata={"response": text[:1024]}),
                status=status,
            )
        return cls(
            message,
            kind=Kind(kind),
            reason=reason,
            details=Details.from_json(details or {}),
            status=status,
        )

    @classmethod
    def wrap(cls, error: object, kind: Kind = Kind.UNKNOWN) -> ApiError:
        """`error` as an `ApiError`: itself when one; else `kind`, its
        message (`str` of it), it as `__cause__`."""
        if isinstance(error, ApiError):
            return error
        wrapped = cls(str(error), kind=kind)
        if isinstance(error, BaseException):
            wrapped.__cause__ = error
        return wrapped


def _is_details(value: Any) -> bool:
    """Whether `value` is the API's `Details`: an object, its `fields` (if
    set) objects of a string `field` and `message`, its `metadata` (if set)
    of strings."""
    if not isinstance(value, dict):
        return False
    fields, metadata = value.get("fields"), value.get("metadata")
    if fields is not None and not (
        isinstance(fields, list)
        and all(
            isinstance(f, dict)
            and isinstance(f.get("field"), str)
            and isinstance(f.get("message"), str)
            for f in fields
        )
    ):
        return False
    return metadata is None or (
        isinstance(metadata, dict)
        and all(isinstance(v, str) for v in metadata.values())
    )


_STATUS_KINDS = {
    400: Kind.INVALID_ARGUMENT,
    401: Kind.UNAUTHENTICATED,
    403: Kind.PERMISSION_DENIED,
    404: Kind.NOT_FOUND,
    409: Kind.ALREADY_EXISTS,
    422: Kind.FAILED_PRECONDITION,
    429: Kind.RESOURCE_EXHAUSTED,
    499: Kind.CANCELLED,
    501: Kind.UNIMPLEMENTED,
    503: Kind.UNAVAILABLE,
    504: Kind.DEADLINE_EXCEEDED,
}


def _status_kind(status: int) -> Kind:
    """The kind of a `status` answer whose body is not the API's error:
    other 5xx `unavailable`, other 4xx `invalid_argument`."""
    if status in _STATUS_KINDS:
        return _STATUS_KINDS[status]
    if status >= 500:
        return Kind.UNAVAILABLE
    if status >= 400:
        return Kind.INVALID_ARGUMENT
    return Kind.UNKNOWN
