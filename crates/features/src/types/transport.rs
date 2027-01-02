use std::time::SystemTime;

use super::execution_partition::ExecutionPartition;
use crate::mentions::IncomingMentionTarget;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncomingMessage {
    pub text: String,
    pub route: String,
    pub room_id: String,
    pub user_id: String,
    pub sender_name: String,
    pub mentions: Vec<IncomingMentionTarget>,
    pub chat_log_id: String,
    pub room_type: String,
    pub room_link_id: String,
    pub thread_id: String,
    pub thread_scope: i64,
    pub message_type: String,
    pub is_mine: bool,
    pub attachment: String,
    pub message_id: String,
    pub source_created_at_ms: i64,
    pub source_generation_id: Option<i64>,
    pub raw_source_log_id: Option<i64>,
    pub source_log_id: Option<i64>,
    pub canonical_message_id: String,
    pub inbox_admitted_at: Option<SystemTime>,
    pub processing_started_at: Option<SystemTime>,
    pub execution_partition: Option<ExecutionPartition>,
}
