use thiserror::Error;

use super::identity::canonical_positive_id;

const MENTION_LINK_BASE_URL: &str = "https://short.holoshi.com/k";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum LinkError {
    #[error("mention message link requires positive numeric room and message identifiers")]
    MessageIdentity,
    #[error("mention thread link requires positive numeric room, thread, and message identifiers")]
    ThreadIdentity,
    #[error("unknown mention source context cannot carry a thread identifier")]
    UnknownWithThread,
    #[error("ordinary mention source context cannot carry a thread identifier")]
    OrdinaryWithThread,
    #[error("mention source thread scope {0} is invalid")]
    Scope(i64),
}

pub fn build_message_link(room_id: &str, message_id: &str) -> Result<String, LinkError> {
    let (Some(room_id), Some(message_id)) = (
        canonical_positive_id(room_id),
        canonical_positive_id(message_id),
    ) else {
        return Err(LinkError::MessageIdentity);
    };
    Ok(format!("{MENTION_LINK_BASE_URL}/m/{room_id}/{message_id}"))
}

pub fn build_thread_link(
    room_id: &str,
    thread_id: &str,
    message_id: &str,
) -> Result<String, LinkError> {
    let (Some(room_id), Some(thread_id), Some(message_id)) = (
        canonical_positive_id(room_id),
        canonical_positive_id(thread_id),
        canonical_positive_id(message_id),
    ) else {
        return Err(LinkError::ThreadIdentity);
    };
    let link = format!("{MENTION_LINK_BASE_URL}/t/{room_id}/{thread_id}");
    if message_id == thread_id {
        Ok(link)
    } else {
        Ok(format!("{link}/{message_id}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceLink {
    Unknown,
    Message(String),
    Thread(String),
}

impl SourceLink {
    pub fn resolve(
        room_id: &str,
        message_id: &str,
        thread_id: &str,
        thread_scope: i64,
    ) -> Result<Self, LinkError> {
        match thread_scope {
            0 if thread_id.is_empty() => Ok(Self::Unknown),
            0 => Err(LinkError::UnknownWithThread),
            1 if thread_id.is_empty() => build_message_link(room_id, message_id).map(Self::Message),
            1 => Err(LinkError::OrdinaryWithThread),
            2.. => build_thread_link(room_id, thread_id, message_id).map(Self::Thread),
            negative => Err(LinkError::Scope(negative)),
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Unknown => "위치 확인 불가",
            Self::Message(_) => "메시지로 이동",
            Self::Thread(_) => "쓰레드로 이동",
        }
    }

    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Unknown => None,
            Self::Message(url) | Self::Thread(url) => Some(url),
        }
    }
}
