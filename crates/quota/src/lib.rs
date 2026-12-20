mod draws;
mod error;
mod ledger;
mod queries;
mod reconciler;
mod retention;
#[cfg(test)]
mod tests;
pub mod usage;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::webhook_inbox::EffectClaim;
use sqlitedb::rusqlite::OptionalExtension;
use sqlitedb::rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use time::{Date, OffsetDateTime};

use chatbot_features::types::{KST, MessageContext, RoomId, ThreadId, UserId, date_only};

pub use draws::reserved_session;
pub use error::Error;
pub use reconciler::InboxDrawReconciler;
pub use retention::{expire_due_draw_claims, prune_terminal_draw_operations, prune_usage_before};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawState {
    Reserved,
    ProviderStarted,
    HandoffCompleted,
    Failed,
    Unknown,
    Released,
}

impl DrawState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::ProviderStarted => "provider_started",
            Self::HandoffCompleted => "handoff_completed",
            Self::Failed => "failed",
            Self::Unknown => "outcome_unknown",
            Self::Released => "released",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        [
            Self::Reserved,
            Self::ProviderStarted,
            Self::HandoffCompleted,
            Self::Failed,
            Self::Unknown,
            Self::Released,
        ]
        .into_iter()
        .find(|state| state.as_str() == value)
    }
}

impl FromSql for DrawState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Self::parse(text)
            .ok_or_else(|| FromSqlError::Other(format!("unknown draw state {text:?}").into()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawOutcome {
    Released,
    HandoffCompleted,
    Failed,
    Unknown,
}

impl DrawOutcome {
    pub const fn state(self) -> DrawState {
        match self {
            Self::Released => DrawState::Released,
            Self::HandoffCompleted => DrawState::HandoffCompleted,
            Self::Failed => DrawState::Failed,
            Self::Unknown => DrawState::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawRequest {
    inbox_claim: Option<Arc<EffectClaim>>,
    message_id: String,
    room_id: Option<RoomId>,
    user_id: Option<UserId>,
    session_id: String,
    requires_existing: bool,
    session_thread: Option<String>,
    thread_id: Option<ThreadId>,
    thread_scope: i64,
    exempt: bool,
    lease: Duration,
}

impl DrawRequest {
    pub fn new(context: &MessageContext, exempt: bool, lease: Duration) -> Self {
        let outbound = context.outbound_thread();
        Self {
            message_id: context.canonical_message_id.clone(),
            inbox_claim: context.inbox_claim.clone(),
            room_id: RoomId::parse(&context.room_id),
            user_id: UserId::parse(&context.user_id),
            session_id: context.active_session_id.clone(),
            session_thread: context
                .session_plan
                .as_ref()
                .and_then(|plan| MessageContext::trimmed_non_empty(&plan.target.scope)),
            requires_existing: context
                .session_plan
                .as_ref()
                .is_some_and(|plan| !plan.target.creating),
            thread_id: outbound.and_then(|thread| thread.thread_id.and_then(ThreadId::parse)),
            thread_scope: outbound.map_or(0, |thread| thread.scope),
            exempt,
            lease,
        }
    }

    pub fn thread_id_str(&self) -> &str {
        self.thread_id.as_ref().map_or("", ThreadId::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawOperation {
    inbox_claim: Option<Arc<EffectClaim>>,
    pub message_id: String,
    pub claim_token: String,
    pub state: DrawState,
    pub remaining: Option<i64>,
    pub new: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub used: i64,
    pub limit: i64,
    pub used_date: Date,
}

pub struct Enforcer {
    db: Arc<StateDb>,
    limit: i64,
    clock: fn() -> SystemTime,
}

impl Enforcer {
    pub fn new(db: Arc<StateDb>, limit: i64) -> Self {
        Self {
            db,
            limit,
            clock: SystemTime::now,
        }
    }

    pub const fn limit(&self) -> i64 {
        self.limit
    }

    pub async fn snapshot(&self, user_id: &str) -> Result<Snapshot, Error> {
        let today = kst_today((self.clock)());
        let used = self.usage(user_id, today).await?;
        Ok(Snapshot {
            used,
            limit: self.limit,
            used_date: today,
        })
    }

    pub async fn usage(&self, user_id: &str, date: Date) -> Result<i64, Error> {
        let (user_id, date) = (user_id.to_owned(), date_only(date));
        self.db
            .read(move |connection| {
                connection
                    .query_row(queries::GET_USAGE, (user_id, date), |row| row.get(0))
                    .optional()
                    .map(Option::unwrap_or_default)
                    .map_err(Error::sql("select image_quota_usage"))
            })
            .await
    }
}

pub fn kst_today(now: SystemTime) -> Date {
    OffsetDateTime::from(now).to_offset(KST).date()
}
