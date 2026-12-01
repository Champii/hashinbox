//! Sessions (design 096): who a bearer token says is calling, checked
//! ([`authenticate`]); a login with a password or the recovery passphrase
//! (with its two-factor code), a key's session signed here for a caller
//! that cannot sign, logging out everywhere, and the scope narrowing every
//! issue checks.

use crypto::{mnemonic::Mnemonic, password};
use diesel::QueryResult;
use dsql::Conn;
use scope::Scopes;

use error::{Context as _, Error, Kind, ResultExt as _, Wrap as _, bail, ensure};

use super::now;
use crate::{
    auth, events,
    models::{
        Caller, Client, Session, User, UserKey,
        session::{Amr, Invalid},
        setting, user, user_2fa,
        user_key::{self, KeySecret},
    },
};

/// The fixed reasons of the login and session errors: what a client acts on.
pub(crate) mod reason {
    /// A login's email, password or two-factor code is wrong, or the
    /// current password or the code of a two-factor change (401).
    pub(crate) const WRONG_CREDENTIALS: &str = "wrong_credentials";
    /// The password was right and the user's two-factor code is needed:
    /// ask it, post again (401).
    pub(crate) const TOTP_REQUIRED: &str = "totp_required";
    /// A genuine session (or key) no longer accepted: expired, or
    /// invalidated since it was issued (401). Log in again.
    pub(crate) const SESSION_EXPIRED: &str = "session_expired";
}

/// A session's length when none is asked: 12 hours, seconds.
pub(crate) const DEFAULT_TTL: i64 = 12 * 60 * 60;

/// Scopes as [`Scopes::pack`] writes them: what a request body carries.
pub(crate) use scope::Packed;

/// A missing, malformed or forged bearer token: 401, no reason.
pub(crate) fn bearer_required() -> Error {
    Error::unauthenticated("a valid bearer token is required")
}

/// A two-factor code needed and not sent (`X-Totp`): 401, `totp_required`.
pub(crate) fn totp_required() -> Error {
    Error::unauthenticated("a two-factor code is required").with_reason(reason::TOTP_REQUIRED)
}

/// A genuine token no longer accepted (expired, invalidated, revoked, its
/// user disabled or its scopes narrowed): 401, `session_expired`.
fn session_expired() -> Error {
    Error::unauthenticated("the session expired or was ended: log in again")
        .with_reason(reason::SESSION_EXPIRED)
}

/// Who `token` (a key's secret `his/…`, or a session JWT) says is calling
/// at `now` (Unix ms), checked: its issuer read, then each model's rule.
///
/// # Errors
///
/// 401 when malformed or forged, or its key or user is not kept;
/// `session_expired` when genuine but no longer accepted; the store.
pub(crate) async fn authenticate(conn: &mut Conn, token: &str, now: i64) -> Result<Caller, Error> {
    if token.starts_with(user_key::SECRET_PREFIX) {
        let secret = KeySecret::parse(token).ok_or_else(bearer_required)?;
        return by_secret(conn, &secret, now).await;
    }
    let session = Session::from_jwt(token, now.div_euclid(1000)).map_err(|invalid| {
        if invalid == Invalid::EXPIRED {
            session_expired()
        } else {
            bearer_required()
        }
    })?;
    match session.client.clone() {
        Client::User(id) => by_user_session(conn, id, session).await,
        Client::Key(id) => by_key_session(conn, id, session, now).await,
    }
}

/// A key's bearer `secret`: its key and user, and a session of the key's
/// scopes issued now, signed by no one.
async fn by_secret(conn: &mut Conn, secret: &KeySecret, now: i64) -> Result<Caller, Error> {
    let hash = secret.hash();
    let found = dsql::read(conn, async |tx| {
        let key = user_key::db::find_by_secret_hash(tx, &hash).await?;
        with_user(tx, key).await
    })
    .await?;
    let (key, user) = found.ok_or_else(bearer_required)?;
    let client = Client::Key(key.id.clone());
    let session = Session::new(client, None, key.scopes.clone(), now.div_euclid(1000), 0);
    ensure!(
        key.accepts(&session, now) && user.accepts(&session, Some(&key), None),
        session_expired()
    );
    let key = Some(key);
    Ok(Caller { user, key, session })
}

/// A user's `session` (`kid: user/{id}`): signed with user `id`'s session
/// secret, and accepted by it.
async fn by_user_session(conn: &mut Conn, id: String, session: Session) -> Result<Caller, Error> {
    let passphrase = session.amr.contains(&Amr::Passphrase);
    let (user, recovery_set_at) = dsql::read(conn, async |tx| {
        let user = user::db::find(tx, &id).await?;
        QueryResult::Ok((user, recovery_set_at(tx, passphrase).await?))
    })
    .await?;
    let user = user
        .filter(|user| session.is_signed_by(&user.session_secret))
        .ok_or_else(bearer_required)?;
    ensure!(
        user.accepts(&session, None, recovery_set_at),
        session_expired()
    );
    Ok(Caller {
        user,
        key: None,
        session,
    })
}

/// A key's `session` (`kid: hip/…`, key `id`) at `now` (Unix ms): signed
/// with the key's secret, and accepted by the key and its user.
async fn by_key_session(
    conn: &mut Conn,
    id: String,
    session: Session,
    now: i64,
) -> Result<Caller, Error> {
    let passphrase = session.amr.contains(&Amr::Passphrase);
    let (found, recovery_set_at) = dsql::read(conn, async |tx| {
        let key = user_key::db::find(tx, &id).await?;
        let found = with_user(tx, key).await?;
        QueryResult::Ok((found, recovery_set_at(tx, passphrase).await?))
    })
    .await?;
    let (key, user) = found
        .filter(|(key, _)| session.is_signed_by(key.secret.as_bytes()))
        .ok_or_else(bearer_required)?;
    ensure!(
        key.accepts(&session, now) && user.accepts(&session, Some(&key), recovery_set_at),
        session_expired()
    );
    let key = Some(key);
    Ok(Caller { user, key, session })
}

/// `key`, if kept, with its user, if kept.
async fn with_user(conn: &mut Conn, key: Option<UserKey>) -> QueryResult<Option<(UserKey, User)>> {
    let Some(key) = key else {
        return Ok(None);
    };
    Ok(user::db::find(conn, &key.user_id)
        .await?
        .map(|user| (key, user)))
}

/// When the recovery passphrase was set (Unix ms), read only for a
/// `passphrase` login's session, the one it can end.
async fn recovery_set_at(conn: &mut Conn, passphrase: bool) -> QueryResult<Option<i64>> {
    if !passphrase {
        return Ok(None);
    }
    setting::db::updated_at(conn, setting::RECOVERY_PASSPHRASE).await
}

/// What a login proves who it is with.
pub(crate) enum Credential {
    /// The user's password.
    Password(String),
    /// The instance's recovery passphrase: 12 BIP39 words, for any user.
    Passphrase(String),
}

impl Credential {
    /// Its `amr` method, as logged.
    fn amr(&self) -> Amr {
        match self {
            Self::Password(_) => Amr::Pwd,
            Self::Passphrase(_) => Amr::Passphrase,
        }
    }
}

/// A login asked for: `POST /v1/session` with a password or the recovery
/// passphrase.
pub(crate) struct Login {
    pub(crate) email: String,
    pub(crate) credential: Credential,
    /// The two-factor code (`X-Totp`), when the user has it on.
    pub(crate) totp: Option<String>,
    /// Fewer scopes than the user's.
    pub(crate) scopes: Option<Packed>,
    /// Seconds, 1 or more.
    pub(crate) ttl: Option<i64>,
}

/// A session issued and its JWT.
pub(crate) struct Issued {
    /// The JWT: the bearer token.
    pub(crate) token: String,
    pub(crate) session: Session,
}

/// `packed` as scopes the schema knows, covered by `within` (the
/// issuer's), each expanded: what a session, key or user may be issued.
///
/// # Errors
///
/// Invalid argument when one does not parse or is unknown; permission denied when one is
/// wider than `within`.
pub(crate) fn narrowed(packed: &Packed, within: &Scopes) -> Result<Scopes, Error> {
    let scopes = unpacked(packed)?;
    auth::covered(within, &scopes)?;
    Ok(scopes.compress())
}

/// `packed` as scopes the schema knows, reading nothing: the shape a
/// request's `scopes` is validated by.
///
/// # Errors
///
/// Invalid argument, field `scopes`, when one does not parse or is unknown.
pub(crate) fn unpacked(packed: &Packed) -> Result<Scopes, Error> {
    let scopes = Scopes::unpack(packed)
        .context("a scope does not parse")
        .field("scopes", "does not parse")?;
    auth::known(&scopes)?;
    Ok(scopes)
}

/// Checks a requested `ttl` (absent: the default): 1 second or more.
///
/// # Errors
///
/// Invalid argument, field `ttl`.
pub(crate) fn check_ttl(ttl: Option<i64>) -> Result<(), Error> {
    ensure!(
        ttl.is_none_or(|ttl| ttl >= 1),
        InvalidArgument,
        field = "ttl",
        "must be 1 second or more"
    );
    Ok(())
}

/// A session of `user`, signed with its session secret, of `scopes`,
/// issued at `issued_at` (Unix seconds) for `ttl` seconds, its login's
/// methods `amr`.
pub(crate) fn issue_for_user(
    user: &User,
    scopes: Scopes,
    ttl: i64,
    amr: Vec<Amr>,
    issued_at: i64,
) -> Issued {
    let client = Client::User(user.id.clone());
    let mut session = Session::new(client, Some(user.id.clone()), scopes, issued_at, ttl);
    session.amr = amr;
    Issued {
        token: session.to_jwt(&user.session_secret),
        session,
    }
}

/// `session` (`user`'s) renewed at `now` (Unix seconds): a password or
/// passphrase login's, more than half its lifetime past, issued again now
/// for its length, its scopes and `amr`; `None` otherwise (a key's, or one
/// younger). No absolute limit: a session in use slides on.
pub(crate) fn renewal(user: &User, session: &Session, now: i64) -> Option<Issued> {
    let login = session
        .amr
        .iter()
        .any(|amr| matches!(amr, Amr::Pwd | Amr::Passphrase));
    let ttl = session.expires_at - session.issued_at;
    let past_half = 2 * (now - session.issued_at) > ttl;
    let renew = matches!(session.client, Client::User(_)) && login && past_half;
    renew.then(|| issue_for_user(user, session.scopes.clone(), ttl, session.amr.clone(), now))
}

/// What a login is checked against, read at `asked_at` (Unix seconds):
/// its user, if kept, and the hash its credential must match.
pub(crate) struct Claim {
    user: Option<User>,
    hash: String,
    asked_at: i64,
}

/// A login's user, its credential proven ([`Claim::check`]), and when the
/// login was asked (Unix seconds).
pub(crate) struct Proven {
    user: User,
    asked_at: i64,
}

/// A login's first step, one read: what `login` is checked against. A
/// wrong email, password, passphrase or code answers the same, after the
/// same hash check: an unknown email's password is checked against a decoy
/// hash, and the passphrase against the recovery hash (the decoy when none
/// is set) whatever the email.
///
/// # Errors
///
/// The store.
pub(crate) async fn claim(conn: &mut Conn, login: &Login) -> Result<Claim, Error> {
    let email = login.email.trim();
    let passphrase = login.credential.amr() == Amr::Passphrase;
    let asked_at = now().div_euclid(1000);
    let (user, recovery) = dsql::read(conn, async |tx| {
        let user = user::db::find_by_email(tx, email).await?;
        let recovery = if passphrase {
            setting::recovery_passphrase(tx).await?
        } else {
            None
        };
        Ok::<_, error::Error>((user, recovery))
    })
    .await?;
    let hash = match login.credential {
        Credential::Password(_) => user.as_ref().and_then(|user| user.password_hash.clone()),
        Credential::Passphrase(_) => recovery,
    };
    let hash = hash.unwrap_or_else(|| password::DECOY.clone());
    Ok(Claim {
        user,
        hash,
        asked_at,
    })
}

impl Claim {
    /// A login's second step: `login`'s credential checked against the
    /// hash, on a blocking thread. It is slow: hold no connection across it.
    ///
    /// # Errors
    ///
    /// Unauthenticated, `wrong_credentials`, for a wrong email, password or
    /// passphrase, or a disabled user.
    pub(crate) async fn check(self, login: &Login) -> Result<Proven, Error> {
        let typed = match &login.credential {
            Credential::Password(typed) => typed.clone(),
            Credential::Passphrase(typed) => {
                Mnemonic::parse(typed).map_or_else(|_| typed.clone(), |words| words.to_string())
            }
        };
        let hash = self.hash;
        let right = tokio::task::spawn_blocking(move || password::verify(&typed, &hash))
            .await
            .wrap(Kind::Unavailable)
            .context("the password check did not finish")?;
        let user = self.user.filter(|user| right && user.disabled_at.is_none());
        let Some(user) = user else {
            let (email, method) = (login.email.trim(), login.credential.amr());
            tracing::info!(target: events::AUTH_LOGIN_FAILED, email, method = method.name());
            bail!(wrong_credentials());
        };
        let asked_at = self.asked_at;
        Ok(Proven { user, asked_at })
    }
}

/// A login's last step: the session `login` asks for, with its user
/// (`proven`), its two-factor code used in one write.
///
/// It is issued as of the read that found the hash it was checked against:
/// a password or passphrase replaced since ends it (`invalidated_at`,
/// `Session::is_ended_by_recovery`), however long the check took.
///
/// # Errors
///
/// Unauthenticated, `wrong_credentials`, for a wrong code, `totp_required`
/// when the rest is right and no code was sent; denied scopes; the store.
pub(crate) async fn login(
    conn: &mut Conn,
    proven: Proven,
    login: Login,
) -> Result<(Issued, User), Error> {
    let Proven { user, asked_at } = proven;
    let (email, method) = (login.email.trim(), login.credential.amr());
    let scopes = match &login.scopes {
        Some(packed) => narrowed(packed, &user.scopes)?,
        None => user.scopes.clone(),
    };
    let ttl = login.ttl.unwrap_or(DEFAULT_TTL);
    let (id, totp, at) = (&user.id, login.totp, now());
    let second = dsql::begin(conn, async |tx| {
        let row = user_2fa::db::find(tx, id).await?;
        let Some(row) = row.filter(|row| row.confirmed_at.is_some()) else {
            return Ok::<_, Error>(false);
        };
        let Some(code) = totp else {
            bail!(totp_required());
        };
        let Some(step) = row.step_of(&code, at) else {
            tracing::info!(target: events::AUTH_LOGIN_FAILED, email, method = method.name());
            bail!(wrong_credentials());
        };
        user_2fa::db::use_step(tx, id, step, at).await?;
        Ok(true)
    })
    .await;
    let coded = second?;
    tracing::info!(target: events::AUTH_LOGIN_OK, email, user = user.id, method = method.name());
    let amr = [Some(method), coded.then_some(Amr::Otp)]
        .into_iter()
        .flatten();
    let issued = issue_for_user(&user, scopes, ttl, amr.collect(), asked_at);
    Ok((issued, user))
}

/// A login's refusal, never saying which part is wrong.
fn wrong_credentials() -> Error {
    Error::unauthenticated("email, password, passphrase or code is wrong")
        .with_reason(reason::WRONG_CREDENTIALS)
}

/// A session of `key`, signed here with its `secret` (the caller's
/// bearer), for `sub`, of `scopes` (the key's when `None`) for `ttl`
/// seconds.
///
/// # Errors
///
/// Denied scopes (their shape and `ttl` are the request's to validate).
pub(crate) fn issue_for_key(
    key: &UserKey,
    secret: &KeySecret,
    sub: Option<String>,
    scopes: Option<&Packed>,
    ttl: Option<i64>,
) -> Result<Issued, Error> {
    let scopes = match scopes {
        Some(packed) => narrowed(packed, &key.scopes)?,
        None => key.scopes.clone(),
    };
    let client = Client::Key(key.id.clone());
    let session = Session::new(
        client,
        sub,
        scopes,
        now().div_euclid(1000),
        ttl.unwrap_or(DEFAULT_TTL),
    );
    Ok(Issued {
        token: session.to_jwt(secret.reveal().as_bytes()),
        session,
    })
}

/// Logs out everywhere: every session `session`'s issuer (its user, or
/// its key) issued until now is refused.
///
/// # Errors
///
/// The store.
pub(crate) async fn invalidate_issuer(
    conn: &mut Conn,
    user: &User,
    session: &Session,
) -> Result<(), Error> {
    let at = now();
    match &session.client {
        Client::User(_) => user::db::invalidate(conn, &user.id, at).await?,
        Client::Key(id) => user_key::db::invalidate(conn, &user.id, id, at).await?,
    };
    Ok(())
}
