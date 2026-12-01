//! The instance's settings over the `setting` model: one written (checked
//! by its declaration first, `setting::writable` and `Setting::validate`),
//! then logged.

use dsql::Conn;

use error::Error;

use crate::{
    events,
    models::setting::{self, Setting},
    usecase::now,
};

/// Keeps `written` ([`setting::writable`], validated). Logged, with the value only
/// when the setting is public.
///
/// # Errors
///
/// The store.
pub(crate) async fn write(conn: &mut Conn, written: Setting) -> Result<Setting, Error> {
    setting::write(conn, &written, now()).await?;
    if written.public {
        tracing::info!(target: events::SETTING_CHANGED, key = written.key, value = %written.value);
    } else {
        tracing::info!(target: events::SETTING_CHANGED, key = written.key);
    }
    Ok(written)
}
