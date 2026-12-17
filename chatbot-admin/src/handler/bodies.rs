use std::ops::Range;

use chatbot_state::session::{Session, Turn};
use serde::Serialize;

use super::super::access::Principal;
use super::super::audit::{Entry, ListPage};
use super::super::backend::Target;
use super::super::chat::{PREVIEW_CHARS, preview_text, since_filtered, turn_time};
use super::super::paging::{Paging, Since};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AuditBody<'a> {
    status: &'static str,
    admin_user_id: &'a str,
    admin_role: &'static str,
    total_count: usize,
    returned_count: usize,
    offset: usize,
    limit: usize,
    has_more: bool,
    next_cursor: String,
    since: String,
    items: Vec<AuditItem>,
}

impl<'a> AuditBody<'a> {
    pub(super) fn new(
        principal: &'a Principal,
        paging: &Paging,
        offset: usize,
        page: ListPage,
    ) -> Self {
        Self {
            status: "ok",
            admin_user_id: &principal.user_id,
            admin_role: principal.role.as_str(),
            total_count: page.total_count,
            returned_count: page.items.len(),
            offset,
            limit: paging.limit,
            has_more: page.has_more,
            next_cursor: page.next_cursor.unwrap_or_default(),
            since: paging.since.map_or_default(Since::utc_text),
            items: page.items.into_iter().map(AuditItem::from).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AuditItem {
    action: String,
    admin_user_id: String,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<AuditTarget>,
}

#[derive(Serialize)]
struct AuditTarget {
    #[serde(rename = "roomId", skip_serializing_if = "String::is_empty")]
    room: String,
    #[serde(rename = "threadId", skip_serializing_if = "String::is_empty")]
    thread: String,
    #[serde(rename = "userId", skip_serializing_if = "String::is_empty")]
    user: String,
}

impl From<Entry> for AuditItem {
    fn from(entry: Entry) -> Self {
        let targeted =
            !(entry.room_id.is_empty() && entry.thread_id.is_empty() && entry.user_id.is_empty());
        Self {
            action: entry.action,
            admin_user_id: entry.admin_user_id,
            created_at: entry.created_at,
            target: targeted.then_some(AuditTarget {
                room: entry.room_id,
                thread: entry.thread_id,
                user: entry.user_id,
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionsBody<'a> {
    status: &'static str,
    room_id: &'a str,
    thread_id: &'a str,
    user_id: &'a str,
    turn_count: usize,
    total_count: usize,
    returned_count: usize,
    offset: usize,
    limit: usize,
    has_more: bool,
    since: String,
    turns: Vec<TurnPreview<'a>>,
}

impl<'a> SessionsBody<'a> {
    pub(super) fn new(target: &'a Target, paging: &Paging, session: &'a Session) -> Self {
        let turns = since_filtered(&session.turns, paging);
        let Range { start, end } = paging.window(&turns);
        let previews: Vec<TurnPreview<'a>> = turns[start..end]
            .iter()
            .map(|turn| TurnPreview::new(turn))
            .collect();
        Self {
            status: "ok",
            room_id: target.room_id.as_str(),
            thread_id: target.thread_id_str(),
            user_id: target.user_id.as_str(),
            turn_count: turns.len(),
            total_count: turns.len(),
            returned_count: previews.len(),
            offset: start,
            limit: paging.limit,
            has_more: end < turns.len(),
            since: paging.since.map_or_default(Since::utc_text),
            turns: previews,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TurnPreview<'a> {
    role: &'static str,
    content_preview: &'a str,
    content_length: usize,
    created_at: String,
    truncated: bool,
}

impl<'a> TurnPreview<'a> {
    fn new(turn: &'a Turn) -> Self {
        let preview = preview_text(&turn.content, PREVIEW_CHARS);
        Self {
            role: turn.role.as_str(),
            content_preview: preview.text,
            content_length: turn.content.chars().count(),
            created_at: turn_time(turn.created_at),
            truncated: preview.truncated,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResetDone<'a> {
    status: &'static str,
    room_id: &'a str,
    thread_id: &'a str,
    user_id: &'a str,
}

impl<'a> ResetDone<'a> {
    pub(super) fn new(target: &'a Target) -> Self {
        Self {
            status: "ok",
            room_id: target.room_id.as_str(),
            thread_id: target.thread_id_str(),
            user_id: target.user_id.as_str(),
        }
    }
}
