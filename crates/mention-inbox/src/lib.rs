mod admission;
pub mod delivery;
mod error;
mod identity;
mod limits;
mod link;
mod lock;
mod model;
mod policy;
mod queries;
mod render;
mod repository;
#[cfg(test)]
mod tests;

pub use admission::AdmissionRecorder;
pub use chatbot_platform::mention_digest::{
    AdmissionMetrics, ClaimResult, ClaimState, ItemState, MAX_CLAIM_ITEMS, PolicyPhase,
    PolicyScope, RecordResult, RepositoryMetrics, Resolution, SendResult, UnknownLabel,
};
pub use error::Error;
pub use identity::{
    canonical_positive_id, claim_id, client_request_id, markdown_sha256, short_claim_id,
};
pub use limits::{MAX_DELIVERY_ATTEMPTS, MAX_MARKDOWN_CHARS};
pub use link::{LinkError, SourceLink, build_message_link, build_thread_link};
pub use model::{Claim, Item, PruneResult, SendFailure};
pub use policy::{AccessPolicy, Policy};
pub use render::{RenderError, render_digest};
pub use repository::{Digest, PruneSettings, StateRepository};
