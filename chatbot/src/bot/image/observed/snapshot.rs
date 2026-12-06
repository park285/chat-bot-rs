use std::fmt;

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

use super::KEY_PREFIX;
use crate::bot::media::json::{
    Members, decode_bool, decode_integer_or_zero, decode_string, field, struct_members,
};
use crate::bot::types::MessageContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorKeyUnavailable;

impl fmt::Display for AnchorKeyUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("observed image anchor key unavailable")
    }
}

impl std::error::Error for AnchorKeyUnavailable {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    pub thread_replies: Option<bool>,
}

impl Serialize for MessageSnapshot {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("MessageSnapshot", 13)?;
        out.serialize_field("roomId", &self.room_id)?;
        out.serialize_field("threadId", &self.thread_id)?;
        out.serialize_field("threadScope", &self.thread_scope)?;
        out.serialize_field("observedThreadId", &self.observed_thread_id)?;
        out.serialize_field("chatLogId", &self.chat_log_id)?;
        out.serialize_field("roomType", &self.room_type)?;
        out.serialize_field("roomLinkId", &self.room_link_id)?;
        out.serialize_field("userId", &self.user_id)?;
        out.serialize_field("canonicalMessageId", &self.canonical_message_id)?;
        out.serialize_field("threadFromChatLogGraft", &self.thread_from_chat_log_graft)?;
        out.serialize_field("threadIdentityKnown", &self.thread_identity_known)?;
        out.serialize_field("threadRepliesEnabled", &(self.thread_replies == Some(true)))?;
        out.serialize_field("threadRepliesKnown", &self.thread_replies.is_some())?;
        out.end()
    }
}

fn text(members: &Members<'_>, key: &str) -> Option<String> {
    field(members, key, decode_string)
}

fn flag(members: &Members<'_>, key: &str) -> Option<bool> {
    field(members, key, decode_bool)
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
            thread_replies: meta.thread_replies,
        }
    }

    pub fn to_context(&self) -> MessageContext {
        MessageContext {
            room_id: self.room_id.clone(),
            thread_id: self.thread_id.clone(),
            thread_scope: self.thread_scope,
            observed_thread_id: self.observed_thread_id.clone(),
            chat_log_id: self.chat_log_id.clone(),
            room_type: self.room_type.clone(),
            room_link_id: MessageContext::trimmed_non_empty(&self.room_link_id),
            user_id: self.user_id.clone(),
            canonical_message_id: self.canonical_message_id.clone(),
            thread_from_chat_log_graft: self.thread_from_chat_log_graft
                || !self.thread_identity_known,
            thread_replies: self.thread_replies,
            ..MessageContext::default()
        }
    }

    pub fn decode(raw: &str) -> Option<Self> {
        let Some(members) = struct_members(raw).ok()? else {
            return Some(Self::default());
        };
        Some(Self {
            room_id: text(&members, "roomId")?,
            thread_id: text(&members, "threadId")?,
            thread_scope: field(&members, "threadScope", decode_integer_or_zero)?,
            observed_thread_id: text(&members, "observedThreadId")?,
            chat_log_id: text(&members, "chatLogId")?,
            room_type: text(&members, "roomType")?,
            room_link_id: text(&members, "roomLinkId")?,
            user_id: text(&members, "userId")?,
            canonical_message_id: text(&members, "canonicalMessageId")?,
            thread_from_chat_log_graft: flag(&members, "threadFromChatLogGraft")?,
            thread_identity_known: flag(&members, "threadIdentityKnown")?,
            thread_replies: flag(&members, "threadRepliesKnown")?
                .then_some(flag(&members, "threadRepliesEnabled")?),
        })
    }
}

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn query_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(char::from(byte));
            }
            b' ' => escaped.push('+'),
            _ => {
                escaped.push('%');
                escaped.push(char::from(HEX_UPPER[usize::from(byte >> 4)]));
                escaped.push(char::from(HEX_UPPER[usize::from(byte & 0x0f)]));
            }
        }
    }
    escaped
}

pub fn escape_key_part(raw: &str) -> String {
    query_escape(raw.trim())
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
