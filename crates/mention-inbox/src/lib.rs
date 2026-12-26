mod admission;
pub mod delivery;
mod error;
mod identity;
mod link;
mod lock;
mod policy;
mod queries;
mod render;
mod repository;
#[cfg(test)]
mod tests;

use std::time::SystemTime;

pub use admission::AdmissionRecorder;
pub use chatbot_platform::mention_digest::{
    AdmissionMetrics, ClaimResult, ClaimState, ItemState, MAX_CLAIM_ITEMS, PolicyPhase,
    PolicyScope, RecordResult, RepositoryMetrics, Resolution, SendResult, UnknownLabel,
};
pub use error::Error;
pub use identity::{
    canonical_positive_id, claim_id, client_request_id, markdown_sha256, short_claim_id,
};
pub use link::{LinkError, SourceLink, build_message_link, build_thread_link};
pub use policy::{AccessPolicy, Policy};
pub use render::{RenderError, render_digest};
pub use repository::{Digest, PruneSettings, StateRepository};

pub const MAX_DELIVERY_ATTEMPTS: i64 = 3;
pub const MAX_MARKDOWN_CHARS: usize = 15_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    pub room_id: String,
    pub target_user_id: String,
    pub source_message_id: String,
    pub source_thread_id: String,
    pub sender_user_id: String,
    pub sender_name_snapshot: String,
    pub source_thread_scope: i64,
    pub mentioned_at: SystemTime,
    pub state: ItemState,
    pub claim_id: String,
    pub resolution: Option<Resolution>,
    pub consumed_at: Option<SystemTime>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub id: String,
    pub room_id: String,
    pub target_user_id: String,
    pub return_message_id: String,
    pub reply_thread_id: String,
    pub reply_thread_scope: i64,
    pub returned_at: SystemTime,
    pub state: ClaimState,
    pub markdown_body: String,
    pub rich_text: bool,
    pub body_sha256: String,
    pub remaining_count: i64,
    pub attempts: i64,
    pub first_attempt_at: Option<SystemTime>,
    pub last_attempt_at: Option<SystemTime>,
    pub completed_at: Option<SystemTime>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneResult {
    pub expired_pending: usize,
    pub deleted_items: usize,
    pub deleted_claims: usize,
    pub pending: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendFailure {
    pub attempts: i64,
    pub state: ClaimState,
}
