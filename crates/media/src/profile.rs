mod controller;
pub mod designated;
mod designated_list;
mod display;
mod history;
mod lookup;
mod media;
mod nicksearch;
mod projection;
mod render;
mod roster;
mod who;

#[cfg(test)]
mod tests;

pub use controller::{Controller, Runtime};
pub use display::{
    designated_name_line, display_nickname, format_history_timestamp, history_display_value,
    normalize_event_timestamp,
};
pub use history::{HistoryEntry, Member, NicknameMatch, latest_nickname, sort_history};
pub use lookup::{BoxError, IrisLookup, Lookup, LookupError, RoomDirectory};
pub use media::{
    MediaDownloader, PROFILE_MEDIA_LIMIT, PROFILE_MEDIA_TIMEOUT, VIDEO_MP4, media_content_type,
};
pub use projection::{
    EventRow, MAX_LOOKUP_ROWS, NicknameProjection, ProjectionError, ProjectionStore,
    SearchSnapshot, event_rows, source_log_id,
};
pub use render::{
    MAX_NICK_SEARCH_SHOWN, MAX_WHO_REPLY_CHARS, NickSearchMatch, NickSearchSource,
    WHO_TRUNCATED_NOTE, render_designated_list, render_designated_search, render_nick_search,
    render_who_messages, sort_nick_search_matches, truncate_who_reply,
};
pub use roster::{DEFAULT_HISTORY_LIMIT, MAX_HISTORY_LIMIT, RoomNames, Roster};

pub use chatbot_platform::digest::log_ref;
