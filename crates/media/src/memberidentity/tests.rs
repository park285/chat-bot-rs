mod dedupe;
mod golden;
mod notify;
mod privacy;

use std::future::{Future, ready};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_state::testsupport::logs::Logs;
use serde_json::{Value, json};

use super::ProjectionInvalidator;
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};

const DEFAULT_TEMPLATES: &str = "bot:\n  profile:\n    nickname_changed: |-\n      닉네임이 변경되었어요!\n      이전 닉네임: {OldNickname}\n      현재 닉네임: {NewNickname}\n";

#[derive(Default)]
struct Recorded {
    sends: Vec<Value>,
    heads: Vec<String>,
    refuse_sends: bool,
    refuse_heads: bool,
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Recorded>>);

impl Recorder {
    fn with<T>(&self, apply: impl FnOnce(&mut Recorded) -> T) -> T {
        apply(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl PolicyReplier for Recorder {
    fn send_reply_with_policy(
        &self,
        context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        let send = json!({
            "canonical": context.canonical_message_id,
            "room": context.room_id,
            "user": context.user_id,
            "thread": context.thread_id,
            "scope": context.thread_scope,
            "message": message,
            "log": policy.failure_log,
        });
        let refused = self.with(|recorded| {
            recorded.sends.push(send);
            recorded.refuse_sends
        });
        ready(!refused)
    }
}

impl ProjectionInvalidator for Recorder {
    type Error = io::Error;

    fn advance_head(
        &self,
        room_id: &str,
        source_log_id: i64,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        let head = format!("{room_id}:{source_log_id}");
        let refused = self.with(|recorded| {
            recorded.heads.push(head);
            recorded.refuse_heads
        });
        ready(if refused {
            Err(io::Error::other("projection store closed"))
        } else {
            Ok(())
        })
    }
}
