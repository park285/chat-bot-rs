mod effect;
mod error;
mod queries;
mod recovery;
mod replay;
mod resolution;
mod settle;
mod snapshot;
mod store;
#[cfg(test)]
mod tests;

use std::mem;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use chatbot_platform::digest::{hex, sha256_hex};
use iris_client::REPLY_ADMISSION_RETENTION;
use iris_client::webhook::Message;
use sqlitedb::{Priority, WriteError, WriteOptions};
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use workercontract::AdmissionResult;

use crate::storage::statedb::{StateDb, Tx, duration_ms};

pub use chatbot_platform::inbox_status::{DeadReason, OUTCOME_UNKNOWN, PERMANENT_FAILURE};
pub use effect::CommandEffect;
pub use effect::EffectClaim;
pub use error::{AdmitError, BoxError, Error};
pub use recovery::{DrawEvidence, ExpiredClaims, RecoveryReconciler, RecoveryResult};
pub use replay::{ReplayStore, prune_nonce};
pub use resolution::{DeadResolution, ResolveDeadError, resolve_dead};
pub use settle::{Settlement, Transition};
pub use snapshot::{ActiveBacklog, ReadySnapshot, TerminalBacklog};

use store::{AdmissionRow, AdmitAbort, ClaimBatch};

pub const SCOPE: &str = "chatbotrs";

const CLAIM_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

pub type PartitionResolver = fn(&Message) -> Option<String>;

pub type AfterCommit = Box<dyn FnOnce() + Send>;

pub type AdmissionWrite =
    Box<dyn FnOnce(&Tx<'_>, SystemTime) -> Result<AfterCommit, BoxError> + Send>;

pub trait AdmissionRecorder: Send + Sync {
    fn prepare_admission(self: Arc<Self>, message: &Message) -> Option<AdmissionWrite>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InboxPolicy {
    pub lease: Duration,
    pub terminal_retention: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    pub message_id: String,
    pub message: Message,
    pub attempts: i64,
    pub created_at: SystemTime,
    pub eligible_at: SystemTime,
    pub claim_token: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaimResult {
    pub items: Vec<Item>,
    pub decode_failed_row_ids: Vec<i64>,
    pub next_available_at: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admitted {
    Accepted,
    Duplicate,
}

pub struct Repository {
    db: Arc<StateDb>,
    policy: InboxPolicy,
    reconciler: Arc<dyn RecoveryReconciler>,
    recovery_positions: recovery::Positions,
    recorder: Option<Arc<dyn AdmissionRecorder>>,
    resolver: PartitionResolver,
}

impl Repository {
    pub fn new(
        db: Arc<StateDb>,
        policy: InboxPolicy,
        reconciler: Arc<dyn RecoveryReconciler>,
        resolver: PartitionResolver,
    ) -> Result<Self, Error> {
        if policy.lease.is_zero() || policy.terminal_retention.is_zero() {
            return Err(Error::Invalid(
                "webhook inbox policy requires positive lease and terminal retention",
            ));
        }
        if policy.terminal_retention <= REPLY_ADMISSION_RETENTION {
            return Err(Error::Invalid(
                "webhook inbox terminal retention must exceed the Iris admission retention; a redelivered webhook would re-execute instead of dedup",
            ));
        }
        Ok(Self {
            db,
            policy,
            reconciler,
            recovery_positions: recovery::Positions::default(),
            recorder: None,
            resolver,
        })
    }

    #[must_use]
    pub fn with_admission_recorder(mut self, recorder: Arc<dyn AdmissionRecorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    pub const fn policy(&self) -> InboxPolicy {
        self.policy
    }

    pub async fn admit(
        &self,
        message: &Message,
        body: &Bytes,
        deadline: Option<Instant>,
    ) -> Result<Admitted, AdmitError> {
        let row = self.admission_row(message, body)?;
        let record = self
            .recorder
            .as_ref()
            .and_then(|recorder| Arc::clone(recorder).prepare_admission(message));
        let options = WriteOptions {
            priority: Priority::Normal,
            deadline,
        };
        let outcome = self
            .db
            .write(options, move |tx| store::admit(tx, &row, record))
            .await;
        match outcome {
            Ok(after_commit) => {
                if let Some(after_commit) = after_commit {
                    after_commit();
                }
                Ok(Admitted::Accepted)
            }
            Err(WriteError::Aborted(AdmitAbort::Duplicate)) => Ok(Admitted::Duplicate),
            Err(WriteError::Aborted(AdmitAbort::Failed(source))) => {
                Err(AdmitError::new(AdmissionResult::Failed, source))
            }
            Err(WriteError::CommitUnknown(source)) => Err(AdmitError::new(
                AdmissionResult::OutcomeUnknown,
                Error::CommitUnknown(source),
            )),
            Err(WriteError::NotStarted(source) | WriteError::RolledBack(source)) => Err(
                AdmitError::new(AdmissionResult::Failed, Error::not_started(source)),
            ),
            Err(WriteError::Expired) => {
                Err(AdmitError::new(AdmissionResult::Failed, Error::Expired))
            }
        }
    }

    fn admission_row(&self, message: &Message, body: &Bytes) -> Result<AdmissionRow, AdmitError> {
        let failed = |source| AdmitError::new(AdmissionResult::Failed, source);
        if body.is_empty() {
            return Err(failed(Error::Invalid(
                "webhook inbox message body is empty",
            )));
        }
        let message_id =
            stable_message_id(message).ok_or_else(|| failed(Error::MissingIdentity))?;
        std::str::from_utf8(body).map_err(|_| {
            AdmitError::new(
                AdmissionResult::Rejected,
                Error::Invalid("webhook inbox message body is not UTF-8"),
            )
        })?;
        let ordering_key = stable_ordering_key(message);
        let partition = (self.resolver)(message)
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map_or_else(|| ordering_key.clone(), ordering_digest);
        Ok(AdmissionRow {
            message_id,
            ordering_key: format!("{ordering_key}:{partition}"),
            payload: body.clone(),
        })
    }

    pub async fn poll(
        &self,
        limit: usize,
        dispatch_ready: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<ClaimResult, Error> {
        match self.db.read(store::availability).await? {
            store::Availability::Ready => self.claim_when(limit, dispatch_ready).await,
            store::Availability::Idle(next_available_at) => Ok(ClaimResult {
                next_available_at,
                ..ClaimResult::default()
            }),
        }
    }

    pub async fn claim(&self, limit: usize) -> Result<ClaimResult, Error> {
        self.claim_when(limit, || true).await
    }

    async fn claim_when(
        &self,
        limit: usize,
        dispatch_ready: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<ClaimResult, Error> {
        if limit == 0 {
            return Ok(ClaimResult::default());
        }
        let token = claim_token()?;
        let guard = ReleaseGuard {
            db: Some(Arc::clone(&self.db)),
            token: token.clone(),
        };
        let batch = ClaimBatch {
            token,
            lease_ms: duration_ms(self.policy.lease),
            limit,
        };
        let outcome = self
            .db
            .write(WriteOptions::default(), move |tx| {
                if !dispatch_ready() {
                    return Ok(ClaimResult::default());
                }
                store::claim(tx, &batch)
            })
            .await;
        let token = guard.disarm();
        match outcome {
            Ok(claimed) => Ok(claimed),
            Err(WriteError::CommitUnknown(source)) => Err(Error::ClaimUnknown {
                source,
                release: release_token(&self.db, token).await.err().map(Box::new),
            }),
            Err(other) => Err(Error::from_write(other)),
        }
    }

    pub async fn prune_terminal_before(
        &self,
        before: SystemTime,
        limit: usize,
        deadline: Option<Instant>,
    ) -> Result<usize, Error> {
        if limit == 0 {
            return Ok(0);
        }
        let retention_ms = duration_ms(self.policy.terminal_retention);
        let before_ms = crate::storage::statedb::unix_ms(before);
        self.db
            .write(recovery::maintenance(deadline), move |tx| {
                store::prune_terminal(tx, retention_ms, before_ms, limit)
            })
            .await
            .map_err(Error::from_write)
    }
}

pub fn stable_message_id(message: &Message) -> Option<String> {
    let id = message.json.message_id.trim();
    (!id.is_empty()).then(|| format!("message:{id}"))
}

pub fn stable_ordering_key(message: &Message) -> String {
    let room = message.room.trim();
    let thread = message.json.thread_id.as_deref().map_or("", str::trim);
    if room.is_empty() || thread.is_empty() {
        ordering_digest(room)
    } else {
        ordering_digest(&format!("{room}\x1f{thread}"))
    }
}

fn ordering_digest(value: &str) -> String {
    format!("sha256:{}", sha256_hex(value.as_bytes()))
}

fn claim_token() -> Result<String, Error> {
    let mut bytes = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::Invalid("generate webhook inbox claim token"))?;
    Ok(hex(&bytes))
}

struct ReleaseGuard {
    db: Option<Arc<StateDb>>,
    token: String,
}

impl ReleaseGuard {
    fn disarm(mut self) -> String {
        self.db = None;
        mem::take(&mut self.token)
    }
}

impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        let Some(db) = self.db.take() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("webhook_inbox_claim_dropped_outside_runtime");
            return;
        };
        let token = mem::take(&mut self.token);
        runtime.spawn(async move {
            if let Err(error) = release_token(&db, token).await {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "webhook_inbox_claim_release_failed"
                );
            }
        });
    }
}

async fn release_token(db: &StateDb, token: String) -> Result<usize, Error> {
    let options = WriteOptions {
        priority: Priority::High,
        deadline: Some(Instant::now() + CLAIM_RELEASE_TIMEOUT),
    };
    db.write(options, move |tx| store::release_claim_token(tx, &token))
        .await
        .map_err(Error::from_write)
}
