mod analytics;
mod controller;
mod cursor;
mod display;
mod events;
mod failure;
mod render;
mod scope;
mod stats;
mod summary;
mod volume;

#[cfg(test)]
mod tests;

pub use analytics::{Analytics, EventPage};
pub use controller::{Controller, Runtime, Sources};
pub use cursor::{CursorError, CursorUpdate, CursorWrite, SummaryCursors};
pub use display::summary_text;
pub use events::{
    EVENT_PAGE_LIMIT, KstDay, MAX_TOTAL_EVENTS, MissingEventTime, PeriodCounters, Tally,
    is_chat_message, is_file_event,
};
pub use failure::PENDING_SUMMARY_KEY;
pub use failure::{BoxError, Failure, StatsError, SummaryError};
pub use render::{BAR_WIDTH, ChatStatsReport, bar, grouped, history_timestamp, render_chat_stats};
pub use scope::{Scope, chat_id};
pub use stats::NICKNAME_HISTORY_LIMIT;
pub use summary::{
    FINISH_RESERVE, JobLimits, MAX_LOOKBACK_SECONDS, MAX_MESSAGE_INPUT_BYTES,
    MAX_PROMPT_MESSAGES_BYTES, MAX_SPEAKER_INPUT_BYTES, MESSAGE_CHARS, MessageFilter,
    OMITTED_CONTENT, PAGE_LIMIT, PromptMessage, SPEAKER_CHARS, SelectedMessages, SourceMessage,
    Summarizer, is_useful_message, prompt_messages_json, recent_messages_request,
    render_summary_reply, select_messages,
};
pub use volume::{TOP_MEMBERS, member_stats_request, render_volume};
