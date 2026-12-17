use std::cmp::Reverse;

use iris_client::{
    EVENT_TYPE_MEMBER_NICKNAME_UPDATED, MemberNicknameUpdatedEvent, NicknameHistorySearchMatch,
    RoomEventRecord,
};

use super::display::normalize_event_timestamp;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryEntry {
    pub old_nickname: String,
    pub new_nickname: String,
    pub timestamp: i64,
}

impl HistoryEntry {
    pub fn new(old_nickname: &str, new_nickname: &str, timestamp: i64) -> Self {
        Self {
            old_nickname: old_nickname.trim().to_owned(),
            new_nickname: new_nickname.trim().to_owned(),
            timestamp,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.old_nickname.trim().is_empty() && self.new_nickname.trim().is_empty()
    }

    pub const fn recency(&self) -> i64 {
        normalize_event_timestamp(self.timestamp)
    }

    pub(super) fn from_room_event(record: &RoomEventRecord) -> Option<(i64, Self)> {
        if record.event_type != EVENT_TYPE_MEMBER_NICKNAME_UPDATED {
            return None;
        }
        let payload = MemberNicknameUpdatedEvent::decode(record.payload.as_bytes()).ok()?;
        let user_id = if payload.user_id > 0 {
            payload.user_id
        } else {
            record.user_id
        };
        let entry = Self::new(
            &payload.previous_display_name,
            &payload.current_display_name,
            normalize_event_timestamp(payload.created_at_ms),
        );
        (user_id > 0 && !entry.is_blank()).then_some((user_id, entry))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Member {
    pub user_id: String,
    pub nickname: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NicknameMatch {
    pub user_id: String,
    pub nickname: String,
    pub history: Vec<HistoryEntry>,
}

impl NicknameMatch {
    pub(super) fn from_history(user_id: String, mut history: Vec<HistoryEntry>) -> Self {
        sort_history(&mut history);
        Self {
            nickname: latest_nickname(&history).to_owned(),
            user_id,
            history,
        }
    }

    pub(super) fn from_search(found: &NicknameHistorySearchMatch) -> Self {
        let history = found
            .history
            .iter()
            .map(|entry| {
                HistoryEntry::new(
                    &entry.previous_display_name,
                    &entry.current_display_name,
                    normalize_event_timestamp(entry.created_at_ms),
                )
            })
            .filter(|entry| !entry.is_blank())
            .collect();
        Self::from_history(found.user_id.to_string(), history)
    }

    pub fn latest_timestamp(&self) -> i64 {
        latest_timestamp(&self.history)
    }
}

pub fn sort_history(history: &mut [HistoryEntry]) {
    history.sort_by_key(|entry| Reverse(entry.recency()));
}

pub fn latest_nickname(history: &[HistoryEntry]) -> &str {
    history
        .first()
        .map_or("", |latest| match latest.new_nickname.trim() {
            "" => latest.old_nickname.trim(),
            current => current,
        })
}

pub fn latest_timestamp(history: &[HistoryEntry]) -> i64 {
    history.first().map_or(0, HistoryEntry::recency)
}

pub fn sort_matches(matches: &mut [NicknameMatch]) {
    matches.sort_by_key(|matched| Reverse(matched.latest_timestamp()));
}
