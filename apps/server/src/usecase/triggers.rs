//! Triggers (a selector, an optional filter, a check and an action on one
//! network) and their runs: list them, create a batch all or none, read,
//! replace and delete one, and list one's runs. A trigger is checked against
//! its network and the actions before it is ever kept.

use std::time::{SystemTime, UNIX_EPOCH};

use ::trigger::{
    actions::{Call, Registry},
    conditions::Logic,
    selection::Selector,
};
use base::Container;
use diesel::OptionalExtension as _;
use dsql::Conn;

use super::Transport;
use crate::models::{
    self, Trigger,
    trigger::{self as triggers, Check, Filter},
};
use error::{Error, Kind, Wrap as _, bail, ensure};

/// A trigger as written: its rules on one network, and the id a create
/// names it by.
pub(crate) struct Definition {
    /// Its slug; required in a create, refused in a replace.
    pub(crate) id: Option<String>,
    pub(crate) chain: String,
    pub(crate) network: String,
    pub(crate) selector: Selector,
    pub(crate) filter: Option<Logic<Filter>>,
    pub(crate) check: Logic<Check>,
    pub(crate) action: Call,
    /// Absent means `true` in a create and the stored value in a replace.
    pub(crate) enabled: Option<bool>,
}

impl Definition {
    /// The trigger it describes as trigger `id` of group `group_id`.
    fn trigger(self, id: String, group_id: String, created_at: i64, updated_at: i64) -> Trigger {
        Trigger {
            id,
            chain: self.chain,
            network: self.network,
            group_id,
            selector: models::Json(self.selector),
            filter: self.filter.map(models::Json),
            check: models::Json(self.check),
            action: models::Json(self.action),
            enabled: self.enabled.unwrap_or(true),
            created_at,
            updated_at,
            last_round: None,
        }
    }
}

/// Stores `definitions` as one group, all or none: 1 to 16 triggers, each
/// with its own id, all on one configured network (the batch validated by
/// the caller).
///
/// # Errors
///
/// Invalid for a broken rule; not found for an unconfigured network or what
/// an action's input names; already exists for an id taken; the store.
pub(crate) async fn create(
    container: &Container<Transport>,
    conn: &mut Conn,
    actions: &Registry<tasks::Job>,
    definitions: Vec<Definition>,
) -> Result<Vec<Trigger>, Error> {
    let now = now()?;
    // One group for the whole batch, so it can be found (and removed) together.
    let group = uuid::Uuid::now_v7().to_string();
    let mut rows: Vec<Trigger> = Vec::with_capacity(definitions.len());
    for definition in definitions {
        // A missing id is the request's to refuse; an empty one fails the
        // trigger's own check.
        let id = definition.id.clone().unwrap_or_default();
        let row = definition.trigger(id, group.clone(), now, now);
        check(container, actions, &row)?;
        rows.push(row);
    }
    let taken = dsql::begin(conn, async |tx| {
        // Every id is checked before any is written: all or none.
        for row in &rows {
            if triggers::db::get_by_id(tx, &row.id)
                .await
                .optional()?
                .is_some()
            {
                return Ok::<_, error::Error>(Some(row.id.clone()));
            }
        }
        triggers::db::insert(tx, rows.clone()).await?;
        Ok(None)
    })
    .await?;
    if let Some(taken) = taken {
        bail!(AlreadyExists, "a trigger with id {taken} exists");
    }
    Ok(rows)
}

/// Trigger `id`.
///
/// # Errors
///
/// Not found for no such trigger; the read.
pub(crate) async fn read(conn: &mut Conn, id: String) -> Result<Trigger, Error> {
    triggers::db::get_by_id(conn, &id)
        .await
        .optional()?
        .ok_or_else(|| Error::not_found("no such trigger"))
}

/// Replaces trigger `id` with `definition` (naming no id, validated by the
/// caller), keeping its id, creation time and group.
///
/// # Errors
///
/// Invalid for a broken rule; not found for no
/// such trigger, an unconfigured network, or what an action's input names;
/// the store.
pub(crate) async fn replace(
    container: &Container<Transport>,
    conn: &mut Conn,
    actions: &Registry<tasks::Job>,
    id: String,
    definition: Definition,
) -> Result<Trigger, Error> {
    let kept = read(conn, id.clone()).await?;
    let definition = Definition {
        enabled: definition.enabled.or(Some(kept.enabled)),
        ..definition
    };
    let row = definition.trigger(id, kept.group_id, kept.created_at, now()?);
    check(container, actions, &row)?;
    let changed = triggers::db::update(conn, &row).await?;
    ensure!(changed != 0, NotFound, "no such trigger");
    Ok(row)
}

/// Deletes trigger `id` and its runs.
///
/// # Errors
///
/// Not found for no such trigger; the store.
pub(crate) async fn delete(conn: &mut Conn, id: String) -> Result<(), Error> {
    let deleted = triggers::db::delete(conn, &id).await?;
    ensure!(deleted != 0, NotFound, "no such trigger");
    Ok(())
}

/// `trigger` before it is ever kept: its network configured, then the
/// model's own rules against `actions` and the network's assets
/// ([`Trigger::validate`]).
fn check(
    container: &Container<Transport>,
    actions: &Registry<tasks::Job>,
    trigger: &Trigger,
) -> Result<(), Error> {
    let network = base::Network::new(base::Chain::new(&trigger.chain), trigger.network.clone());
    let assets = &container.service(&network)?.assets;
    trigger.validate(actions, &network, assets)
}

/// Unix ms.
fn now() -> Result<i64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap(Kind::Internal)?;
    i64::try_from(elapsed.as_millis()).wrap(Kind::Internal)
}
