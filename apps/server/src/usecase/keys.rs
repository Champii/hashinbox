//! Keys (design 096): created by their user (a session, or a key holding
//! `users.keys`), their scopes covered by the creator's, the secret shown
//! once; listed without secrets; revoked; rotated (every session it signed
//! until now refused).

use dsql::{Conn, Page};
use scope::Scopes;

use super::{
    now,
    sessions::{Packed, narrowed},
};
use crate::{
    error::Error,
    events,
    models::{
        User, UserKey,
        user_key::{self, KeySecret},
    },
};

/// A key asked for: `POST /v1/user/keys`.
pub(crate) struct NewKey {
    /// What it is for.
    pub(crate) name: String,
    /// Packed; the creator's when `None`.
    pub(crate) scopes: Option<Packed>,
    /// Unix ms it stops working; `None`: never.
    pub(crate) expires_at: Option<i64>,
}

/// A key of `user` it asked for, its scopes covered by `within` (the
/// creator's session's); and its secret's text, shown this once.
///
/// # Errors
///
/// Invalid or denied scopes; the OS's random bytes; the store.
pub(crate) async fn create(
    conn: &mut Conn,
    user: &User,
    within: &Scopes,
    new: NewKey,
) -> Result<(UserKey, String), Error> {
    let scopes = match &new.scopes {
        Some(packed) => narrowed(packed, within)?,
        None => within.clone(),
    };
    let secret = KeySecret::generate()?;
    let key = UserKey::new(
        user.id.clone(),
        new.name,
        scopes,
        new.expires_at,
        &secret,
        now(),
    )?;
    user_key::db::insert(conn, &key).await?;
    tracing::info!(target: events::AUTH_KEY_CREATED, key = key.id, user = user.id);
    Ok((key, secret.reveal().to_owned()))
}

/// A page of `user_id`'s keys, by id; never a secret.
///
/// # Errors
///
/// The store.
pub(crate) async fn list_page(
    conn: &mut Conn,
    user_id: &str,
    page: Page<String>,
) -> Result<Vec<UserKey>, Error> {
    Ok(user_key::db::find_page_of_user(conn, user_id, page).await?)
}

/// Runs `change` (revoke or invalidate) on `user`'s key `id` at now: the
/// key, changed.
async fn change(
    conn: &mut Conn,
    user: &User,
    id: &str,
    change: impl AsyncFnOnce(&mut Conn, &str, &str, i64) -> diesel::QueryResult<usize>,
) -> Result<UserKey, Error> {
    let at = now();
    let changed = dsql::begin(conn, async |tx| {
        if change(tx, &user.id, id, at).await? == 0 {
            return Ok(None);
        }
        user_key::db::find(tx, id).await
    })
    .await?;
    changed.ok_or_else(|| Error::not_found("no such key, or revoked already"))
}

/// Revokes `user`'s key `id`: it and every session it signed refused for
/// good.
///
/// # Errors
///
/// Not found when `user` has no such key, or it is revoked; the store.
pub(crate) async fn revoke(conn: &mut Conn, user: &User, id: &str) -> Result<(), Error> {
    change(conn, user, id, user_key::db::revoke).await?;
    tracing::info!(target: events::AUTH_KEY_REVOKED, key = id, user = user.id);
    Ok(())
}

/// Rotates `user`'s key `id`: every session it signed until now refused;
/// the key keeps working.
///
/// # Errors
///
/// Not found when `user` has no such key; the store.
pub(crate) async fn rotate(conn: &mut Conn, user: &User, id: &str) -> Result<UserKey, Error> {
    change(conn, user, id, user_key::db::invalidate).await
}
