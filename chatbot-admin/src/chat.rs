use std::fmt::Write as _;

use chatbot_platform::health::DependencySnapshot;
use chatbot_state::session::memoryv2::memtypes::Timestamp;
use chatbot_state::session::{Session, Turn};

use super::access::Principal;
use super::backend::Target;
use super::paging::{Paging, utc_seconds};
use super::runtime::RuntimeSummary;

pub const PREVIEW_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview<'a> {
    pub text: &'a str,
    pub truncated: bool,
}

pub fn preview_text(input: &str, max_chars: usize) -> Preview<'_> {
    let input = input.trim();
    if max_chars == 0 {
        return Preview {
            text: "",
            truncated: !input.is_empty(),
        };
    }
    match input.char_indices().nth(max_chars) {
        None => Preview {
            text: input,
            truncated: false,
        },
        Some((cut, _)) => Preview {
            text: input[..cut].trim(),
            truncated: true,
        },
    }
}

pub fn render_status_chat(
    principal: &Principal,
    snapshot: &DependencySnapshot,
    runtime: &RuntimeSummary,
) -> String {
    let deps = snapshot.dependencies;
    let mut problems = snapshot.problems.clone();
    problems.sort_unstable();
    let problems = if problems.is_empty() {
        "없음".to_owned()
    } else {
        problems.join(", ")
    };
    format!(
        "관리자 상태: {}\n권한: {} ({})\n의존성: valkey={} iris={} stateDB={}\n런타임: guard={} metrics={} transport={}\n문제: {problems}",
        snapshot.status_text(),
        principal.user_id,
        principal.role.as_str(),
        deps.valkey,
        deps.iris,
        deps.state_db,
        runtime.guard_enabled,
        runtime.metrics_enabled,
        runtime.transport,
    )
}

pub fn render_session_chat(target: &Target, session: &Session, paging: &Paging) -> String {
    render_session_chat_fields(
        [
            target.room_id.as_str(),
            target.thread_id_str(),
            target.user_id.as_str(),
        ],
        session,
        paging,
    )
}

pub fn render_session_chat_fields(
    [room_id, thread_id, user_id]: [&str; 3],
    session: &Session,
    paging: &Paging,
) -> String {
    let turns = since_filtered(&session.turns, paging);
    let window = paging.window(&turns);
    let mut text = format!(
        "세션 조회: room={room_id} thread={thread_id} user={user_id} returned={} total={} offset={} limit={}",
        window.len(),
        turns.len(),
        window.start,
        paging.limit,
    );
    for (index, turn) in turns[window].iter().enumerate() {
        let preview = preview_text(&turn.content, PREVIEW_CHARS);
        let ellipsis = if preview.truncated { "..." } else { "" };
        let _ = write!(
            text,
            "\n{}. {} {}: {}{ellipsis}",
            index + 1,
            turn_time(turn.created_at),
            turn.role.as_str(),
            preview.text,
        );
    }
    text
}

pub fn since_filtered<'a>(turns: &'a [Turn], paging: &Paging) -> Vec<&'a Turn> {
    turns
        .iter()
        .filter(|turn| {
            paging
                .since
                .is_none_or(|since| since.includes(turn.created_at))
        })
        .collect()
}

pub fn turn_time(created_at: Timestamp) -> String {
    created_at
        .truncate_seconds()
        .format()
        .unwrap_or_else(|_| utc_seconds(created_at.unix_seconds()))
}
