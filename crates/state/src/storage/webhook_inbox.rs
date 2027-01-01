mod admission;
mod effect;
mod error;
mod positions;
mod queries;
mod reconciler;
mod recovery;
mod replay;
mod repository;
mod resolution;
mod settle;
mod snapshot;
mod store;
#[cfg(test)]
mod tests;

pub use chatbot_platform::inbox_status::{DeadReason, OUTCOME_UNKNOWN, PERMANENT_FAILURE};
pub use effect::CommandEffect;
pub use effect::EffectClaim;
pub use error::{AdmitError, BoxError, Error};
pub use reconciler::{DrawEvidence, RecoveryReconciler};
pub use recovery::{ExpiredClaims, RecoveryResult};
pub use replay::{ReplayStore, prune_nonce};
pub use resolution::{DeadResolution, ResolveDeadError, resolve_dead};
pub use settle::{Settlement, Transition};
pub use snapshot::{ActiveBacklog, ReadySnapshot, TerminalBacklog};

pub use admission::{
    AdmissionRecorder, AdmissionWrite, AfterCommit, ClaimResult, Item, PartitionResolver, SCOPE,
};
pub use repository::{Admitted, InboxPolicy, Repository, stable_message_id, stable_ordering_key};
