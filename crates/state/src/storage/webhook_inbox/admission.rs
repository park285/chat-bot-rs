use super::error::BoxError;
use crate::storage::statedb::Tx;
use iris_client::webhook::Message;
use std::sync::Arc;
use std::time::SystemTime;

pub const SCOPE: &str = "chatbotrs";

pub type PartitionResolver = fn(&Message) -> Option<String>;

pub type AfterCommit = Box<dyn FnOnce() + Send>;

pub type AdmissionWrite =
    Box<dyn FnOnce(&Tx<'_>, SystemTime) -> Result<AfterCommit, BoxError> + Send>;

pub trait AdmissionRecorder: Send + Sync {
    fn prepare_admission(self: Arc<Self>, message: &Message) -> Option<AdmissionWrite>;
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
