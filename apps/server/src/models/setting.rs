//! `setting`: the instance's settings, one row per key written; a key with
//! no row is its default. Every key is declared here, in code, by
//! `settings!`: its description, type, default, visibility (public,
//! private or secret) and its check. A row's `public` mirrors the
//! declaration on each write and is never taken from a request.

use std::collections::BTreeMap;

use diesel::prelude::*;
use dsql::Conn;
use error::{Context as _, Kind, ResultExt as _, Wrap as _, ensure};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::schema::setting;
use error::Error;

/// Declares the settings, each as
///
/// ```text
/// /// Its description (every doc line, joined).
/// name: Type = default, public | private | secret, valid = |value: &Type| -> bool,
/// ```
///
/// and generates, from them:
/// - `name(conn)`: the key's typed value, its default when no row is
///   kept (the doc comment is the function's);
/// - [`writable`]: a key's JSON value parsed into its type, reading
///   nothing; an unknown key or a wrong type is
///   [`Error::invalid_argument`], a secret key
///   [`Error::permission_denied`]; [`write`] keeps it;
/// - [`Setting::validate`]: its value checked by its key's `valid`, a
///   failed check [`Error::invalid_argument`];
/// - [`put`]: parsed and checked, for server code, a secret key too;
/// - [`list`]: every key, as a [`Listed`].
///
/// `Type` is (de)serialized by serde. `public` means its value may be sent
/// in any response, to anyone (`GET /v1/version`); `private`, only to a
/// caller holding `settings:read`; `secret`, never: listed only as set or
/// not, and written by server code alone ([`put`]). A key's name must
/// not be `write`, `writable`, `create`, `list` or `declared`, nor a statement's
/// (`find`, `find_all`, `updated_at`, `delete`, `replace`).
macro_rules! settings {
    (@visibility public) => { Visibility::Public };
    (@visibility private) => { Visibility::Private };
    (@visibility secret) => { Visibility::Secret };
    (
        $(
            $(#[doc = $doc:literal])+
            $key:ident: $type:ty = $default:expr, $visibility:ident, valid = $valid:expr
        ),+ $(,)?
    ) => {
        $(
            $(#[doc = $doc])+
            ///
            /// Its default when no row is kept.
            ///
            /// # Errors
            ///
            /// The read, or a kept value that is not its type.
            #[allow(dead_code, reason = "a reader is there for each key, used or not")]
            pub(crate) async fn $key(conn: &mut Conn) -> error::Result<$type> {
                let kept = db::find(conn, stringify!($key)).await?;
                value_of(stringify!($key), kept.as_deref(), || $default)
            }
        )+

        /// `value` as `key`'s, once it parses as the key's type, unchecked
        /// ([`Setting::validate`]): the setting it makes, and the key's
        /// visibility.
        ///
        /// # Errors
        ///
        /// [`Error::invalid_argument`] for an unknown key or a wrong type.
        fn declared(key: &str, value: Value) -> Result<(Setting, Visibility), Error> {
            $(
                if key == stringify!($key) {
                    let description = description(&[$($doc),+]);
                    let typed: $type = serde_json::from_value(value)
                        .wrap(Kind::InvalidArgument)
                        .context(format_args!("setting {key} must be a {}", stringify!($type)))
                        .field("value", format!("not a {}", stringify!($type)))?;
                    let visibility = settings!(@visibility $visibility);
                    let setting = Setting {
                        key: key.to_owned(),
                        value: serde_json::to_value(&typed).wrap(Kind::Internal)?,
                        default: serde_json::to_value::<$type>($default).wrap(Kind::Internal)?,
                        public: visibility == Visibility::Public,
                        description,
                        type_name: stringify!($type).to_owned(),
                    };
                    return Ok((setting, visibility));
                }
            )+
            Err(Error::invalid_argument(format!("no setting {key}")))
        }

        impl Setting {
            /// Checks its value by its key's check, reading nothing.
            ///
            /// # Errors
            ///
            /// [`Error::invalid_argument`] for an unknown key, a wrong type or
            /// a failed check.
            pub(crate) fn validate(&self) -> Result<(), Error> {
                let key = self.key.as_str();
                $(
                    if key == stringify!($key) {
                        let description = description(&[$($doc),+]);
                        let typed: $type = serde_json::from_value(self.value.clone())
                            .wrap(Kind::InvalidArgument)
                            .context(format_args!("setting {key} must be a {}", stringify!($type)))
                            .field("value", format!("not a {}", stringify!($type)))?;
                        let valid: fn(&$type) -> bool = $valid;
                        ensure!(
                            valid(&typed),
                            Error::invalid_argument(format!(
                                "setting {key}: the value is refused. {description}"
                            ))
                            .field("value", "refused by the setting's check")
                        );
                        return Ok(());
                    }
                )+
                Err(Error::invalid_argument(format!("no setting {key}")))
            }
        }

        /// Every key, in declaration order: a public or private one with
        /// its value (its default when no row is kept), a secret one only
        /// as set or not; one read.
        ///
        /// # Errors
        ///
        /// The read, or a kept value that is not its key's type.
        pub(crate) async fn list(conn: &mut Conn) -> error::Result<Vec<Listed>> {
            let kept = db::find_all(conn).await?;
            Ok(vec![$({
                let (key, visibility) = (stringify!($key), settings!(@visibility $visibility));
                let description = description(&[$($doc),+]);
                if visibility == Visibility::Secret {
                    Listed::Secret(SecretSetting {
                        key: key.to_owned(),
                        set: kept.contains_key(key),
                        description,
                    })
                } else {
                    Listed::Value(Setting {
                        key: key.to_owned(),
                        value: serde_json::to_value(value_of::<$type>(
                            key,
                            kept.get(key).map(String::as_str),
                            || $default,
                        )?).wrap(error::Kind::Internal)?,
                        default: serde_json::to_value::<$type>($default).wrap(error::Kind::Internal)?,
                        public: visibility == Visibility::Public,
                        description,
                        type_name: stringify!($type).to_owned(),
                    })
                }
            },)+])
        }
    };
}

/// The setting `value` makes `key`, once it parses as the key's type and
/// the key is not secret, unchecked ([`Setting::validate`]): what `PUT
/// /v1/settings/{key}` may write ([`write`]). Reads nothing.
///
/// # Errors
///
/// [`Error::invalid_argument`] for an unknown key or a wrong type;
/// [`Error::permission_denied`] for a secret key (only server code sets
/// one, [`put`]).
pub(crate) fn writable(key: &str, value: Value) -> Result<Setting, Error> {
    let (setting, visibility) = declared(key, value)?;
    ensure!(
        visibility != Visibility::Secret,
        PermissionDenied,
        "setting {key} is secret: only the server sets it"
    );
    Ok(setting)
}

/// Keeps `setting` (from [`writable`], validated) at `now` (Unix ms).
///
/// # Errors
///
/// The store.
pub(crate) async fn write(conn: &mut Conn, setting: &Setting, now: i64) -> Result<(), Error> {
    let value = setting.value.to_string();
    db::replace(conn, &setting.key, &value, setting.public, now).await?;
    Ok(())
}

/// Keeps `value` as `key`'s at `now` (Unix ms), checked as [`writable`]
/// checks it, replacing the row when there is one: server code's writer, a
/// secret key too. Whether it replaced one.
///
/// # Errors
///
/// [`Error::invalid_argument`] for an unknown key, a wrong type or a failed
/// check; the store.
pub(crate) async fn put(conn: &mut Conn, key: &str, value: Value, now: i64) -> Result<bool, Error> {
    let (setting, _) = declared(key, value)?;
    setting.validate()?;
    let value = setting.value.to_string();
    let replaced = db::find(conn, key).await?.is_some();
    db::replace(conn, key, &value, setting.public, now).await?;
    Ok(replaced)
}

/// The public settings' values, by key (the default when never written).
///
/// # Errors
///
/// The store.
pub(crate) async fn public(conn: &mut Conn) -> Result<BTreeMap<String, Value>, Error> {
    let settings = list(conn).await?.into_iter();
    let public = settings.filter_map(|listed| match listed {
        Listed::Value(setting) if setting.public => Some((setting.key, setting.value)),
        _ => None,
    });
    Ok(public.collect())
}

/// The recovery passphrase's key (design 096).
pub(crate) const RECOVERY_PASSPHRASE: &str = "recovery_passphrase";

settings! {
    /// The instance's name: shown in the top-left corner of the dashboard and its page title.
    instance: String = "hashinbox".to_owned(), public, valid = |name: &String| (1..=64).contains(&name.chars().count()),
    /// The argon2id hash of the recovery passphrase (12 BIP39 words, never kept): it signs in as any user. Optional: the root creates, replaces or removes it (`/v1/recovery`).
    recovery_passphrase: Option<String> = None, secret, valid = |hash: &Option<String>| hash.as_deref().is_some_and(|hash| hash.starts_with("$argon2id$")),
}

/// Who may see a setting's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    /// Anyone, in any response (`GET /v1/version`).
    Public,
    /// A caller holding `settings:read`.
    #[allow(dead_code, reason = "no private setting is declared yet")]
    Private,
    /// No one: listed only as set or not, set by server code alone.
    Secret,
}

/// A setting as listed: its value, or for a secret one only whether it is
/// set.
#[derive(Clone, Debug, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub(crate) enum Listed {
    /// A public or private setting, its value shown.
    Value(Setting),
    /// A secret setting: never its value.
    Secret(SecretSetting),
}

/// A secret setting as listed: never its value or default.
#[derive(Clone, Debug, PartialEq, Serialize, utoipa::ToSchema)]
pub(crate) struct SecretSetting {
    /// Its name: `recovery_passphrase`.
    pub(crate) key: String,
    /// Whether it has been set.
    pub(crate) set: bool,
    /// What it is for: its declaration's doc comment.
    pub(crate) description: String,
}

/// A setting as listed: its key, value, default and declaration.
#[derive(Clone, Debug, PartialEq, Serialize, utoipa::ToSchema)]
pub(crate) struct Setting {
    /// Its name: `instance`.
    pub(crate) key: String,
    /// Its value, JSON of its type; the default when never written.
    pub(crate) value: Value,
    /// Its default, JSON of its type.
    pub(crate) default: Value,
    /// Whether its value may be sent in any response, to anyone.
    pub(crate) public: bool,
    /// What it is for: its declaration's doc comment.
    pub(crate) description: String,
    /// Its Rust type, as declared: `String`.
    #[serde(rename = "type")]
    pub(crate) type_name: String,
}

/// A declaration's doc lines, joined by spaces.
fn description(lines: &[&str]) -> String {
    let lines = lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join(" ")
}

/// `kept` (key `key`'s stored JSON) as its type; `default()` when `None`.
///
/// # Errors
///
/// When the kept JSON is not that type.
fn value_of<T: DeserializeOwned>(
    key: &str,
    kept: Option<&str>,
    default: impl FnOnce() -> T,
) -> error::Result<T> {
    use error::Context as _;
    kept.map_or_else(
        || Ok(default()),
        |kept| {
            serde_json::from_str(kept)
                .wrap(error::Kind::Internal)
                .with_context(|| format!("kept setting {key} is not its type"))
        },
    )
}

/// The `setting` table's statements.
pub(crate) mod db {
    #[allow(clippy::wildcard_imports, reason = "the model file's own items")]
    use super::*;
    use dsql::{Conn, prelude::RunQueryDsl};

    /// Key `key`'s kept JSON, if written.
    pub(crate) async fn find(conn: &mut Conn, key: &str) -> QueryResult<Option<String>> {
        setting::table
            .find(key)
            .select(setting::value)
            .first(conn)
            .await
            .optional()
    }

    /// Every kept JSON, by key.
    pub(crate) async fn find_all(conn: &mut Conn) -> QueryResult<BTreeMap<String, String>> {
        let rows = setting::table
            .select((setting::key, setting::value))
            .load::<(String, String)>(conn)
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// When key `key` was last written (Unix ms), if it is kept.
    pub(crate) async fn updated_at(conn: &mut Conn, key: &str) -> QueryResult<Option<i64>> {
        setting::table
            .find(key)
            .select(setting::updated_at)
            .first(conn)
            .await
            .optional()
    }

    /// Drops key `key`'s row (its default again): whether one was kept.
    pub(crate) async fn delete(conn: &mut Conn, key: &str) -> QueryResult<bool> {
        diesel::delete(setting::table.find(key))
            .execute(conn)
            .await
            .map(|deleted| deleted == 1)
    }

    /// Keeps `value` (JSON) as key `key`'s at `now` (Unix ms), `public` as
    /// declared; replaces the row when there is one.
    pub(crate) async fn replace(
        conn: &mut Conn,
        key: &str,
        value: &str,
        public: bool,
        now: i64,
    ) -> QueryResult<()> {
        diesel::replace_into(setting::table)
            .values((
                setting::key.eq(key),
                setting::value.eq(value),
                setting::public.eq(public),
                setting::updated_at.eq(now),
            ))
            .execute(conn)
            .await
            .map(drop)
    }
}
