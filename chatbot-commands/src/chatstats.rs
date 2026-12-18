mod analytics;
mod controller;
mod cursor;
mod display;
mod events;
mod failure;
mod render;
mod stats;
mod summary;
mod volume;

#[cfg(test)]
mod tests;

use chatbot_features::irisreply::truncated_hash;
use chatbot_features::types::{MessageContext, RoomId, ThreadId, UserId};

pub use analytics::{Analytics, EventPage};
pub use controller::{Controller, Runtime, Sources};
pub use cursor::{CursorError, CursorUpdate, CursorWrite, SummaryCursors};
pub use display::summary_text;
pub use events::{
    EVENT_PAGE_LIMIT, KstDay, MAX_TOTAL_EVENTS, MissingEventTime, PeriodCounters, Tally,
    is_chat_message, is_file_event,
};
pub use failure::{BoxError, Failure, StatsError, SummaryError};
pub use render::{BAR_WIDTH, ChatStatsReport, bar, grouped, history_timestamp, render_chat_stats};
pub use stats::NICKNAME_HISTORY_LIMIT;
pub use summary::{
    FINISH_RESERVE, JobLimits, MAX_LOOKBACK_SECONDS, MAX_MESSAGE_INPUT_BYTES,
    MAX_PROMPT_MESSAGES_BYTES, MAX_SPEAKER_INPUT_BYTES, MESSAGE_CHARS, MessageFilter,
    OMITTED_CONTENT, PAGE_LIMIT, PromptMessage, SPEAKER_CHARS, SelectedMessages, SourceMessage,
    Summarizer, is_useful_message, prompt_messages_json, recent_messages_request,
    render_summary_reply, select_messages,
};
pub use volume::{TOP_MEMBERS, member_stats_request, render_volume};

pub(crate) const PENDING_SUMMARY_KEY: &str = "bot.chat_summary.delivery_pending";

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
