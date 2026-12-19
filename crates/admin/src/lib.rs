pub mod audit;

mod access;
mod backend;
mod chat;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
mod handler;
mod paging;
mod query;
mod ratelimit;
mod request;
mod response;
mod runtime;
#[cfg(test)]
mod tests;

pub use access::{Authorizer, Denial, HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID, Principal, Role};
pub use backend::{AnalyticsSource, AuditTrail, Backend, SessionTargets, Target, TargetError};
pub use chat::{Preview, preview_text, render_session_chat, render_status_chat};
pub use chatbot_observability::health::{
    DependencySnapshot, DependencyStatus, Probed, Probes, StatusSource, log_iris_failure,
    probe_dependencies, ready_status_text,
};
pub use handler::Handler;
pub use paging::{Paging, PagingError, Since};
pub use ratelimit::RateLimiter;
pub use request::MAX_BODY_BYTES;
pub use runtime::{
    DrawCountersSummary, DrawPoolSummary, RuntimeSummary, StatusResponse, WorkerProfileSummary,
};
