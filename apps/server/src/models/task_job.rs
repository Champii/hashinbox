//! One job of the queue as read (`q`, [`Job`]), and the broadcast job's
//! stored state ([`Progress`]).

use base::Network;
use dsql::Keyed;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{task::Task, transaction::TransactionId};

/// One job of the queue: the job, when it was queued and last written (Unix
/// ms), and for a broadcast, the transaction it recorded (txid) and whether
/// it was sent (none and false for other kinds).
pub(crate) struct Job {
    pub(crate) job: tasks::Job,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) txid: Option<String>,
    pub(crate) accepted: bool,
}

/// Row `id` of the queue, with when it was queued and last written.
impl TryFrom<(i64, Task, i64, i64)> for Job {
    type Error = error::Error;

    fn try_from((id, row, created_at, updated_at): (i64, Task, i64, i64)) -> error::Result<Self> {
        let job = row.into_job(id)?;
        let (txid, accepted) = progress(job.state.as_ref());
        Ok(Self {
            job,
            created_at,
            updated_at,
            txid,
            accepted,
        })
    }
}

/// `(updated_at, id)`, written `"{updated_at}:{id}"`.
impl Keyed for Job {
    type Key = (i64, i64);

    fn key(&self) -> (i64, i64) {
        (self.updated_at, self.job.id.0.cast_signed())
    }
}

/// How far a job got: its state, once its transaction is recorded.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Progress {
    /// The current version's id (txid).
    pub(crate) txid: String,
    /// Whether it was sent: a node accepted it, or may hold it.
    pub(crate) sent: bool,
    /// The versions it replaced, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) replaced: Vec<String>,
    /// The replacements it sent, refused ones too.
    #[serde(default)]
    pub(crate) bumps: u32,
    /// What the current version's builder chose (`base::Builder::save`):
    /// what a bump loads. `None` for a job queued before it was kept: it is
    /// watched, never bumped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) builder: Option<Value>,
    /// The versions that are cancels (txids), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cancels: Vec<String>,
    /// How it ended; `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<Outcome>,
    /// Why it failed, as the job's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

/// How a payment was resolved: a terminal state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Outcome {
    /// A version of the payment is in a final block: done.
    Final,
    /// A version is in a final block, reverted: only its fee paid.
    Reverted,
    /// Every version expired (Solana) and no new one could be recorded: no
    /// bump left, or not signable or fundable.
    #[serde(alias = "dead")]
    Expired,
    /// Every node refused it when first sent.
    Refused,
    /// A cancel is in a final block: the payment never will be.
    Cancelled,
    /// Its index was given up or its row forgotten (a jump read past it).
    Forgotten,
}

impl Progress {
    /// The id of each version sent on `network`, the current one last.
    pub(crate) fn ids(&self, network: &Network) -> error::Result<Vec<TransactionId>> {
        let versions = self.replaced.iter().chain(std::iter::once(&self.txid));
        Ok(versions
            .map(|txid| TransactionId::new(network, txid))
            .collect::<Result<_, _>>()?)
    }
}

/// A broadcast's recorded transaction (txid), once recorded, and whether it
/// was sent; `None` and `false` for other kinds.
pub(crate) fn progress(state: Option<&Value>) -> (Option<String>, bool) {
    let Some(progress) = state
        .cloned()
        .and_then(|state| serde_json::from_value::<Progress>(state).ok())
    else {
        return (None, false);
    };
    (Some(progress.txid), progress.sent)
}
