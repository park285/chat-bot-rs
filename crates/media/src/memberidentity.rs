use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_session::messages::Catalog;
use iris_client::{EVENT_TYPE_MEMBER_NICKNAME_UPDATED, MemberNicknameUpdatedEvent};

use crate::profile::{
    NicknameProjection, ProjectionError, Roster, designated_name_line, history_display_value,
    log_ref,
};
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};

#[cfg(test)]
mod tests;

pub const DEDUPER_CAPACITY: usize = 4096;
const NICKNAME_CHANGED_KEY: &str = "bot.profile.nickname_changed";
const OLD_NICKNAME_PLACEHOLDER: &str = "{OldNickname}";
const NEW_NICKNAME_PLACEHOLDER: &str = "{NewNickname}";
const MISSING_PREVIOUS: &str = "(이전 닉 없음)";
const MISSING_CURRENT: &str = "(현재 닉 없음)";
const NOTIFICATION_POLICY: ReplyPolicy = ReplyPolicy {
    request_phase: "",
    failure_log: "send_nickname_change_notification_failed",
    on_success: None,
    on_failure: None,
};

pub trait ProjectionInvalidator: Sync {
    type Error: std::error::Error + 'static;

    fn advance_head(
        &self,
        room_id: &str,
        source_log_id: i64,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

impl ProjectionInvalidator for NicknameProjection {
    type Error = ProjectionError;

    async fn advance_head(&self, room_id: &str, source_log_id: i64) -> Result<(), ProjectionError> {
        Self::advance_head(self, room_id, source_log_id).await
    }
}

#[derive(Debug, Default)]
struct SeenEvents {
    seen: HashSet<(i64, i64)>,
    order: VecDeque<(i64, i64)>,
}

#[derive(Debug, Default)]
pub struct NicknameEventDeduper {
    events: Mutex<SeenEvents>,
}

impl NicknameEventDeduper {
    fn mark_unseen(&self, chat_id: i64, source_log_id: i64) -> bool {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (chat_id, source_log_id);
        if !events.seen.insert(key) {
            return false;
        }
        if events.order.len() == DEDUPER_CAPACITY
            && let Some(evicted) = events.order.pop_front()
        {
            events.seen.remove(&evicted);
        }
        events.order.push_back(key);
        true
    }
}

pub struct Deps<R, P> {
    pub replier: R,
    pub catalog: Arc<Catalog>,
    pub roster: Arc<Roster>,
    pub projection: Option<P>,
    pub banned_user_ids: HashSet<String>,
}

pub struct Controller<R, P> {
    deps: Deps<R, P>,
    events: NicknameEventDeduper,
}

struct NicknameChange<'a> {
    chat_id: i64,
    source_log_id: i64,
    user_id: String,
    previous: &'a str,
    current: &'a str,
}

impl<'a> NicknameChange<'a> {
    fn from_event(event: &'a MemberNicknameUpdatedEvent) -> Option<Self> {
        let previous = event.previous_display_name.trim();
        let current = event.current_display_name.trim();
        let valid = event.chat_id > 0
            && event.source_log_id > 0
            && event.user_id > 0
            && !current.is_empty()
            && previous != current;
        valid.then(|| Self {
            chat_id: event.chat_id,
            source_log_id: event.source_log_id,
            user_id: event.user_id.to_string(),
            previous,
            current,
        })
    }
}

fn decode(text: &str) -> Option<MemberNicknameUpdatedEvent> {
    if text.trim().is_empty() {
        return None;
    }
    MemberNicknameUpdatedEvent::decode(text.as_bytes()).ok()
}

pub fn fill_nickname_template(template: &str, previous: &str, current: &str) -> String {
    let mut filled = String::with_capacity(template.len() + previous.len() + current.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        filled.push_str(&rest[..start]);
        let candidate = &rest[start..];
        if let Some(after) = candidate.strip_prefix(OLD_NICKNAME_PLACEHOLDER) {
            filled.push_str(previous);
            rest = after;
        } else if let Some(after) = candidate.strip_prefix(NEW_NICKNAME_PLACEHOLDER) {
            filled.push_str(current);
            rest = after;
        } else {
            filled.push('{');
            rest = &candidate[1..];
        }
    }
    filled.push_str(rest);
    filled
}

impl<R: PolicyReplier, P: ProjectionInvalidator> Controller<R, P> {
    pub fn new(deps: Deps<R, P>) -> Self {
        Self {
            deps,
            events: NicknameEventDeduper::default(),
        }
    }

    pub async fn handle_event(
        &self,
        message_type: &str,
        text: &str,
        meta: &MessageContext,
    ) -> bool {
        if message_type.trim() != EVENT_TYPE_MEMBER_NICKNAME_UPDATED {
            return false;
        }
        self.handle_nickname_updated(text, meta).await;
        true
    }

    pub async fn handle_nickname_updated(&self, text: &str, meta: &MessageContext) {
        let Some(event) = decode(text) else {
            tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), event_type = EVENT_TYPE_MEMBER_NICKNAME_UPDATED, payload_bytes = text.len(), "member_identity_event_decode_failed");
            return;
        };
        let Some(change) = NicknameChange::from_event(&event) else {
            return;
        };
        if self.deps.banned_user_ids.contains(&change.user_id)
            || !self
                .events
                .mark_unseen(change.chat_id, change.source_log_id)
        {
            return;
        }
        let mut target = meta.clone();
        target.room_id = change.chat_id.to_string();
        target.thread_id.clear();
        target.thread_scope = 0;
        self.invalidate_projection(&target.room_id, change.source_log_id)
            .await;
        tracing::info!(room = %target.room_id, user_id = %log_ref(&change.user_id), source_log_id = change.source_log_id, "member_nickname_updated_received");
        let message = self.notification(&change, &target.room_id);
        self.deps
            .replier
            .send_reply_with_policy(&target, &message, NOTIFICATION_POLICY)
            .await;
    }

    async fn invalidate_projection(&self, room_id: &str, source_log_id: i64) {
        let Some(projection) = self.deps.projection.as_ref() else {
            return;
        };
        if let Err(error) = projection.advance_head(room_id, source_log_id).await {
            tracing::warn!(room = %room_id, source_log_id, error = &error as &(dyn std::error::Error + 'static), "nickname_projection_advance_head_failed");
        }
    }

    fn notification(&self, change: &NicknameChange<'_>, room_id: &str) -> String {
        let previous = history_display_value(change.previous, MISSING_PREVIOUS);
        let current = history_display_value(change.current, MISSING_CURRENT);
        let mut message = self.deps.catalog.lookup(NICKNAME_CHANGED_KEY).map_or_else(
            || NICKNAME_CHANGED_KEY.to_owned(),
            |template| fill_nickname_template(template, &previous, &current),
        );
        let names = self.deps.roster.designated_names(room_id);
        if let Some(line) = designated_name_line(&change.user_id, change.current, names) {
            message.push('\n');
            message.push_str(&line);
        }
        message
    }
}
