use chatbot_features::irisreply::truncated_hash;
use chatbot_features::types::{MessageContext, RoomId, ThreadId, UserId};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Scope {
    room: Option<RoomId>,
    user: Option<UserId>,
    thread: Option<ThreadId>,
}

impl Scope {
    pub fn new(room_id: &str, user_id: &str, thread_id: &str) -> Self {
        Self {
            room: RoomId::parse(room_id),
            user: UserId::parse(user_id),
            thread: ThreadId::parse(thread_id),
        }
    }

    pub fn from_meta(meta: &MessageContext) -> Self {
        let thread = if meta.thread_scope > 1 {
            meta.observed_thread_id.as_str()
        } else {
            ""
        };
        Self::new(&meta.room_id, &meta.user_id, thread)
    }

    pub fn room_id(&self) -> &str {
        self.room.as_ref().map_or("", RoomId::as_str)
    }

    pub fn user_id(&self) -> &str {
        self.user.as_ref().map_or("", UserId::as_str)
    }

    pub fn thread_id(&self) -> &str {
        self.thread.as_ref().map_or("", ThreadId::as_str)
    }

    pub const fn is_addressable(&self) -> bool {
        self.room.is_some() && self.user.is_some()
    }

    pub fn cache_key(&self) -> String {
        let joined = format!("{}:{}:{}", self.room_id(), self.user_id(), self.thread_id());
        format!("chat-summary:{}", truncated_hash(&joined))
    }

    pub fn prompt_thread(&self) -> &str {
        self.thread.as_ref().map_or("root", ThreadId::as_str)
    }
}

pub fn chat_id(raw: &str) -> Option<i64> {
    raw.trim().parse().ok()
}
