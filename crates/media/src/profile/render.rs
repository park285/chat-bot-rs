use std::cmp::Reverse;
use std::fmt::Write as _;

use super::display::{
    designated_name_line, display_nickname, format_history_timestamp, history_display_value,
};
use super::history::{HistoryEntry, NicknameMatch, latest_timestamp};
use super::roster::RoomNames;

pub const MAX_WHO_REPLY_CHARS: usize = 65_536;
pub const WHO_TRUNCATED_NOTE: &str = "\n\n메시지 길이 제한으로 일부 이력을 생략했습니다.";
pub const MAX_NICK_SEARCH_SHOWN: usize = 50;
const COMPACT_TRANSITION_CHARS: usize = 36;
const WHO_TARGET_FALLBACK: &str = "멘션 대상";
const UNKNOWN_CURRENT_NICK: &str = "(현재 닉 불명)";
const UNNAMED: &str = "(이름 없음)";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NickSearchSource {
    Current,
    Past,
    Designated,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NickSearchMatch {
    pub user_id: String,
    pub current_nick: String,
    pub sources: Vec<NickSearchSource>,
    pub history: Vec<HistoryEntry>,
}

impl NickSearchMatch {
    fn missing_current_nick(&self) -> bool {
        display_nickname(&self.current_nick).is_empty()
    }
}

pub fn sort_nick_search_matches(matches: &mut [NickSearchMatch]) {
    matches.sort_by(|left, right| {
        left.missing_current_nick()
            .cmp(&right.missing_current_nick())
            .then_with(|| latest_timestamp(&right.history).cmp(&latest_timestamp(&left.history)))
            .then_with(|| left.user_id.cmp(&right.user_id))
    });
}

fn designated_display_name(name: &str) -> String {
    history_display_value(name, UNNAMED)
}

fn who_target_label(nickname: &str) -> String {
    history_display_value(nickname, WHO_TARGET_FALLBACK)
}

pub fn render_who_messages(
    results: &[NicknameMatch],
    designated: Option<&RoomNames>,
) -> Vec<String> {
    results
        .iter()
        .enumerate()
        .map(|(index, result)| {
            let line = designated_name_line(&result.user_id, &result.nickname, designated);
            render_who_message(result, line.as_deref(), index + 1, results.len())
        })
        .collect()
}

fn visible_history(history: &[HistoryEntry]) -> Vec<&HistoryEntry> {
    let mut entries: Vec<&HistoryEntry> =
        history.iter().filter(|entry| !entry.is_blank()).collect();
    entries.sort_by_key(|entry| Reverse(entry.recency()));
    entries
}

fn render_who_message(
    result: &NicknameMatch,
    designated_line: Option<&str>,
    position: usize,
    total: usize,
) -> String {
    let entries = visible_history(&result.history);
    let mut body = String::from("닉네임 변경 이력");
    if total > 1 {
        let _ = write!(body, " ({position}/{total})");
    }
    let _ = write!(body, "\n대상: {}", who_target_label(&result.nickname));
    if let Some(line) = designated_line {
        let _ = write!(body, "\n{line}");
    }
    let _ = write!(body, "\n총 {}건 · 최신순", entries.len());
    if entries.is_empty() {
        body.push_str("\n\n변경 이력이 없습니다.");
    }
    for (ordinal, entry) in entries.iter().enumerate() {
        let _ = write!(body, "\n\n{}. ", ordinal + 1);
        if entry.timestamp > 0 {
            body.push_str(&format_history_timestamp(entry.timestamp));
        } else {
            body.push_str("시간 정보 없음");
        }
        push_transition(&mut body, &entry.old_nickname, &entry.new_nickname);
        if body.len() > MAX_WHO_REPLY_CHARS * 4 {
            break;
        }
    }
    truncate_who_reply(body)
}

fn push_transition(body: &mut String, old_nickname: &str, new_nickname: &str) {
    let old = history_display_value(old_nickname, "(이전 없음)");
    let new = history_display_value(new_nickname, "(현재 없음)");
    let separator = if split_transition(&old, &new) {
        "\n   → "
    } else {
        " → "
    };
    let _ = write!(body, "\n   {old}{separator}{new}");
}

fn split_transition(old: &str, new: &str) -> bool {
    let multiline = |value: &str| value.contains(['\r', '\n']);
    multiline(old)
        || multiline(new)
        || old.contains("://")
        || new.contains("://")
        || old.chars().count() + new.chars().count() > COMPACT_TRANSITION_CHARS
}

pub fn truncate_who_reply(message: String) -> String {
    let Some((cut, _)) = message.char_indices().nth(MAX_WHO_REPLY_CHARS) else {
        return message;
    };
    let note_chars = WHO_TRUNCATED_NOTE.chars().count();
    let keep = MAX_WHO_REPLY_CHARS - note_chars;
    let end = message
        .char_indices()
        .nth(keep)
        .map_or(cut, |(index, _)| index);
    let mut truncated = message;
    truncated.truncate(end);
    truncated.push_str(WHO_TRUNCATED_NOTE);
    truncated
}

pub fn render_nick_search(
    query: &str,
    matches: &[NickSearchMatch],
    designated: Option<&RoomNames>,
) -> String {
    let query_label = designated_display_name(query);
    let mut body = format!(
        "🔎 '{query_label}' → 지금 누구?\n검색 결과 {}명",
        matches.len()
    );
    for (ordinal, matched) in matches.iter().take(MAX_NICK_SEARCH_SHOWN).enumerate() {
        let current = history_display_value(&matched.current_nick, UNKNOWN_CURRENT_NICK);
        let _ = write!(body, "\n\n{}. {current}", ordinal + 1);
        if let Some(line) =
            designated_name_line(&matched.user_id, &matched.current_nick, designated)
        {
            let _ = write!(body, "\n   {line}");
        }
        body.push_str("\n   매칭: ");
        push_source_label(&mut body, &matched.sources, &query_label);
    }
    if let Some(hidden) = matches
        .len()
        .checked_sub(MAX_NICK_SEARCH_SHOWN)
        .filter(|hidden| *hidden > 0)
    {
        let _ = write!(body, "\n\n외 {hidden}명은 생략했습니다.");
    }
    body
}

fn push_source_label(body: &mut String, sources: &[NickSearchSource], query_label: &str) {
    if sources.is_empty() {
        body.push_str("알 수 없음");
        return;
    }
    let has_current = sources.contains(&NickSearchSource::Current);
    let start = body.len();
    for source in sources {
        if has_current && *source == NickSearchSource::Past {
            continue;
        }
        if body.len() > start {
            body.push_str(", ");
        }
        match source {
            NickSearchSource::Current => body.push_str("현재 닉"),
            NickSearchSource::Past => {
                let _ = write!(body, "이전 닉 '{query_label}'");
            }
            NickSearchSource::Designated => {
                let _ = write!(body, "고정닉 '{query_label}'");
            }
        }
    }
}

struct DesignatedEntry<'a> {
    name: String,
    user_id: &'a str,
    current: String,
}

pub fn render_designated_list(designated: &RoomNames, current_by_id: &RoomNames) -> String {
    let mut entries: Vec<DesignatedEntry<'_>> = designated
        .iter()
        .map(|(user_id, name)| {
            let user_id = user_id.trim();
            DesignatedEntry {
                name: display_nickname(name),
                user_id,
                current: current_by_id
                    .get(user_id)
                    .map_or_else(String::new, |nick| display_nickname(nick)),
            }
        })
        .collect();
    entries.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.user_id.cmp(right.user_id))
    });
    let mut body = format!("고정닉 목록 — {}명", entries.len());
    for entry in &entries {
        let _ = write!(body, "\n• {}", designated_display_name(&entry.name));
        if !entry.current.is_empty() && entry.current != entry.name {
            let _ = write!(body, " — 현재: {}", entry.current);
        }
    }
    body
}

pub fn render_designated_search(
    query: &str,
    user_ids: &[String],
    current_by_id: &RoomNames,
) -> String {
    let mut body = format!(
        "🔎 고정닉 '{}' → 지금 누구?\n검색 결과 {}명",
        designated_display_name(query),
        user_ids.len()
    );
    for (ordinal, user_id) in user_ids.iter().enumerate() {
        let current = history_display_value(
            current_by_id.get(user_id).map_or("", String::as_str),
            UNKNOWN_CURRENT_NICK,
        );
        let _ = write!(body, "\n\n{}. {current}", ordinal + 1);
    }
    body
}
