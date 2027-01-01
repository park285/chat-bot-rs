use std::num::NonZeroU32;

use chatbot_emoticon::parse::Command;
use iris_client::{QueryRecentMessagesRequest, RecentMessage};

use super::reply_format::REPLY_HEADING;
use crate::chatstats::scope::Scope;

pub const PAGE_LIMIT: usize = 1000;
pub const MAX_LOOKBACK_SECONDS: i64 = 7 * 24 * 60 * 60;

pub fn recent_messages_request(
    chat_id: i64,
    scope: &Scope,
    now_unix: i64,
) -> QueryRecentMessagesRequest {
    let thread = scope.thread_id();
    let mut request = QueryRecentMessagesRequest::new(chat_id)
        .with_since_created_at(now_unix.saturating_sub(MAX_LOOKBACK_SECONDS))
        .with_until_created_at(now_unix);
    if let Some(limit) = NonZeroU32::new(u32::try_from(PAGE_LIMIT).unwrap_or(u32::MAX)) {
        request = request.with_limit(limit);
    }
    if !thread.is_empty() {
        request = request.with_thread_id(thread);
    }
    request
}

pub fn is_useful_message(text: &str, progress: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && !matches!(Command::parse(trimmed), Some(Command::ChatSummary))
        && trimmed != progress.trim()
        && !trimmed.starts_with(REPLY_HEADING)
}

#[derive(Clone, Copy, Debug)]
pub struct MessageFilter<'a> {
    pub after: i64,
    pub trigger_chat_log_id: &'a str,
    pub progress: &'a str,
}

impl MessageFilter<'_> {
    pub fn keeps(&self, message: &RecentMessage) -> bool {
        message.sequence_id > self.after
            && !self.is_trigger(message)
            && is_useful_message(&message.message, self.progress)
    }

    fn is_trigger(&self, message: &RecentMessage) -> bool {
        let trigger = self.trigger_chat_log_id.trim();
        !trigger.is_empty() && message.chat_log_id.trim() == trigger
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedMessages {
    pub messages: Vec<RecentMessage>,
    pub rebase: bool,
}

impl SelectedMessages {
    pub fn cursor(&self) -> i64 {
        max_sequence(&self.messages)
    }
}

fn max_sequence(messages: &[RecentMessage]) -> i64 {
    messages
        .iter()
        .map(|message| message.sequence_id)
        .fold(0, i64::max)
}

pub fn select_messages(
    mut page: Vec<RecentMessage>,
    mut filter: MessageFilter<'_>,
    now_unix: i64,
) -> SelectedMessages {
    page.truncate(PAGE_LIMIT);
    let rebase = filter.after > 0 && !page.is_empty() && max_sequence(&page) < filter.after;
    if rebase {
        filter.after = 0;
    }
    page.retain(|message| filter.keeps(message));
    page.sort_by_key(|message| (message.sequence_id, message.created_at));
    let oldest = now_unix.saturating_sub(MAX_LOOKBACK_SECONDS);
    page.retain(|message| message.created_at >= oldest);
    SelectedMessages {
        messages: page,
        rebase,
    }
}
