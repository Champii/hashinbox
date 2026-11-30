//! Column types stored the same on every backend: as text, or as a signed
//! 64-bit integer.

use std::fmt::Debug;

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    serialize::{self, IsNull, Output, ToSql},
    sql_types::Text,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::Backend;

/// A value stored as JSON text.
#[derive(Clone, Debug, PartialEq, Eq, AsExpression, FromSqlRow)]
#[diesel(sql_type = Text)]
pub struct Json<T>(pub T);

impl<T: Serialize + Debug> ToSql<Text, Backend> for Json<T> {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Backend>) -> serialize::Result {
        write_text(serde_json::to_string(&self.0)?, out)
    }
}

impl<T: DeserializeOwned> FromSql<Text, Backend> for Json<T> {
    fn from_sql(
        value: <Backend as diesel::backend::Backend>::RawValue<'_>,
    ) -> deserialize::Result<Self> {
        let text = <String as FromSql<Text, Backend>>::from_sql(value)?;
        Ok(Self(serde_json::from_str(&text)?))
    }
}

/// Binds `text`, made while binding, as a text value: each backend keeps an
/// owned value its own way.
///
/// # Errors
///
/// When the backend cannot take it.
#[cfg(feature = "sqlite")]
pub fn write_text(text: String, out: &mut Output<'_, '_, Backend>) -> serialize::Result {
    out.set_value(text);
    Ok(IsNull::No)
}

/// Binds `text`, made while binding, as a text value: each backend keeps an
/// owned value its own way.
///
/// # Errors
///
/// When the backend cannot take it.
#[cfg(feature = "pg")]
pub fn write_text(text: String, out: &mut Output<'_, '_, Backend>) -> serialize::Result {
    std::io::Write::write_all(out, text.as_bytes())?;
    Ok(IsNull::No)
}

/// `value` as a stored integer.
///
/// # Errors
///
/// When it is above `i64::MAX`.
pub fn int(value: u64) -> anyhow::Result<i64> {
    Ok(i64::try_from(value)?)
}

/// A stored integer as `u64`.
///
/// # Errors
///
/// When it is negative.
pub fn uint(value: i64) -> anyhow::Result<u64> {
    Ok(u64::try_from(value)?)
}

/// Stores a type as text on every backend, by its `Display` and `FromStr`.
/// The type also derives `AsExpression` and `FromSqlRow` with
/// `#[diesel(sql_type = Text)]`:
///
/// ```ignore
/// #[derive(Debug, dsql::diesel::expression::AsExpression, dsql::diesel::deserialize::FromSqlRow)]
/// #[diesel(sql_type = dsql::diesel::sql_types::Text)]
/// struct NoteId(String);
/// dsql::text!(NoteId);
/// ```
#[macro_export]
macro_rules! text {
    ($type:ty) => {
        impl $crate::diesel::serialize::ToSql<$crate::diesel::sql_types::Text, $crate::Backend>
            for $type
        {
            fn to_sql<'b>(
                &'b self,
                out: &mut $crate::diesel::serialize::Output<'b, '_, $crate::Backend>,
            ) -> $crate::diesel::serialize::Result {
                $crate::write_text(::std::string::ToString::to_string(self), out)
            }
        }

        impl $crate::diesel::deserialize::FromSql<$crate::diesel::sql_types::Text, $crate::Backend>
            for $type
        {
            fn from_sql(
                value: <$crate::Backend as $crate::diesel::backend::Backend>::RawValue<'_>,
            ) -> $crate::diesel::deserialize::Result<Self> {
                let text = <::std::string::String as $crate::diesel::deserialize::FromSql<
                    $crate::diesel::sql_types::Text,
                    $crate::Backend,
                >>::from_sql(value)?;
                Ok(text.parse::<$type>()?)
            }
        }
    };
}
