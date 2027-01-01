use chatbot_features::types::MessageContext;
use chatbot_platform::key::escape_key_part;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const KEY_PREFIX: &str = "bot:observed:image:v2:{records}:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("observed image anchor key unavailable")]
pub struct AnchorKeyUnavailable;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MessageSnapshot {
    pub room_id: String,
    pub thread_id: String,
    pub thread_scope: i64,
    pub observed_thread_id: String,
    pub chat_log_id: String,
    pub room_type: String,
    pub room_link_id: String,
    pub user_id: String,
    pub canonical_message_id: String,
    pub thread_from_chat_log_graft: bool,
    pub thread_identity_known: bool,
    #[serde(flatten)]
    pub thread_replies: ThreadReplies,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ThreadReplies {
    thread_replies_enabled: bool,
    thread_replies_known: bool,
}

impl From<Option<bool>> for ThreadReplies {
    fn from(preference: Option<bool>) -> Self {
        Self {
            thread_replies_enabled: preference == Some(true),
            thread_replies_known: preference.is_some(),
        }
    }
}

impl From<ThreadReplies> for Option<bool> {
    fn from(replies: ThreadReplies) -> Self {
        replies
            .thread_replies_known
            .then_some(replies.thread_replies_enabled)
    }
}

impl MessageSnapshot {
    pub fn from_context(meta: &MessageContext) -> Self {
        Self {
            room_id: meta.room_id.clone(),
            thread_id: meta.thread_id.clone(),
            thread_scope: meta.thread_scope,
            observed_thread_id: meta.observed_thread_id.clone(),
            chat_log_id: meta.chat_log_id.clone(),
            room_type: meta.room_type.clone(),
            room_link_id: meta.room_link_id.clone().unwrap_or_default(),
            user_id: meta.user_id.clone(),
            canonical_message_id: meta.canonical_message_id.clone(),
            thread_from_chat_log_graft: meta.thread_from_chat_log_graft,
            thread_identity_known: true,
            thread_replies: meta.thread_replies.into(),
        }
    }

    pub fn to_context(&self) -> MessageContext {
        MessageContext {
            thread_scope: self.thread_scope,
            observed_thread_id: self.observed_thread_id.clone(),
            chat_log_id: self.chat_log_id.clone(),
            room_type: self.room_type.clone(),
            room_link_id: MessageContext::trimmed_non_empty(&self.room_link_id),
            canonical_message_id: self.canonical_message_id.clone(),
            thread_from_chat_log_graft: self.thread_from_chat_log_graft
                || !self.thread_identity_known,
            thread_replies: self.thread_replies.into(),
            ..MessageContext::with_scope(&self.room_id, &self.thread_id, &self.user_id)
        }
    }
}

pub fn key(meta: &MessageContext, anchor: &str) -> Result<String, AnchorKeyUnavailable> {
    let room_id = meta.room_id.trim();
    let anchor = anchor.trim();
    if room_id.is_empty() || anchor.is_empty() {
        return Err(AnchorKeyUnavailable);
    }
    Ok(format!(
        "{KEY_PREFIX}{}:anchor:{}",
        escape_key_part(room_id),
        escape_key_part(anchor)
    ))
}

fn first_present<'a>(candidates: impl IntoIterator<Item = &'a String>) -> &'a str {
    candidates
        .into_iter()
        .map(|candidate| candidate.trim())
        .find(|candidate| !candidate.is_empty())
        .unwrap_or_default()
}

pub fn store_key(meta: &MessageContext) -> Result<String, AnchorKeyUnavailable> {
    let anchor = first_present([&meta.chat_log_id, &meta.observed_thread_id, &meta.thread_id]);
    key(meta, anchor)
}

pub fn lookup_key(meta: &MessageContext) -> Result<String, AnchorKeyUnavailable> {
    let anchor = first_present([&meta.observed_thread_id, &meta.thread_id]);
    key(meta, anchor)
}
