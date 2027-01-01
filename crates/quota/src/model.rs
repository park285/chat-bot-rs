use std::sync::Arc;
use std::time::Duration;

use chatbot_features::types::{MessageContext, RoomId, ThreadId, UserId};
use chatbot_state::storage::webhook_inbox::EffectClaim;
use sqlitedb::rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use time::Date;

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
    pub(super) inbox_claim: Option<Arc<EffectClaim>>,
    pub(super) message_id: String,
    pub(super) room_id: Option<RoomId>,
    pub(super) user_id: Option<UserId>,
    pub(super) session_id: String,
    pub(super) requires_existing: bool,
    pub(super) session_thread: Option<String>,
    pub(super) thread_id: Option<ThreadId>,
    pub(super) thread_scope: i64,
    pub(super) exempt: bool,
    pub(super) lease: Duration,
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
    pub(super) inbox_claim: Option<Arc<EffectClaim>>,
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
