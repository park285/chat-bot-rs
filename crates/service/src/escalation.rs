use std::future::Future;
use std::sync::Arc;

use chatbot_features::abuse::{self, StateTracker};
use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_guard::promptguard::{
    BlockedError, BlockingGuard, CheckError, Decision, Enforcement, Source,
};
use chatbot_observability::labels::EscalationStage;
use chatbot_observability::{Event, Metrics};
use chatbot_platform::digest::log_ref;

use super::reply::Replies;

const SAFETY_BLOCKED_KEY: &str = "bot.errors.safety_blocked";
const TEMPLATE_FAILED_KEY: &str = "bot.errors.template_failed";

pub trait Tracker: Sync {
    type Error: std::error::Error + Send + 'static;

    fn muted(&self, key: &str) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    fn record(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<abuse::Outcome>, Self::Error>> + Send;
}

impl Tracker for Option<StateTracker> {
    type Error = abuse::Error;

    async fn muted(&self, key: &str) -> Result<bool, abuse::Error> {
        match self {
            Some(tracker) => tracker.muted(key).await,
            None => Ok(false),
        }
    }

    async fn record(&self, key: &str) -> Result<Option<abuse::Outcome>, abuse::Error> {
        match self {
            Some(tracker) => tracker.record(key).await.map(Some),
            None => Ok(None),
        }
    }
}

pub fn escalation_key(meta: &MessageContext) -> Option<String> {
    let user_id = meta.user_id.trim();
    if user_id.is_empty() {
        return None;
    }
    let room_id = Some(meta.room_id.trim())
        .filter(|room| !room.is_empty())
        .unwrap_or("room-root");
    Some(format!("{room_id}/{user_id}"))
}

pub fn attributable_to_user(blocked: &BlockedError) -> bool {
    blocked.decision == Decision::Block
        && !blocked.families.is_empty()
        && matches!(blocked.source, Source::UserPrompt | Source::ImagePrompt)
}

pub struct Escalation<K> {
    tracker: K,
    guard: BlockingGuard,
    metrics: Arc<Metrics>,
}

impl<K: Tracker> Escalation<K> {
    pub const fn new(tracker: K, guard: BlockingGuard, metrics: Arc<Metrics>) -> Self {
        Self {
            tracker,
            guard,
            metrics,
        }
    }

    pub async fn reject_if_muted(&self, meta: &MessageContext) -> bool {
        let Some(key) = escalation_key(meta) else {
            return false;
        };
        match self.tracker.muted(&key).await {
            Ok(false) => false,
            Ok(true) => {
                self.metrics.count(Event::BotIgnored);
                tracing::info!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    "guard_escalation_muted_ignored"
                );
                true
            }
            Err(error) => {
                self.metrics
                    .observe_guard_escalation_fail_open(EscalationStage::MutedCheck);
                tracing::warn!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    error = &error as &(dyn std::error::Error + 'static),
                    "guard_escalation_check_failed"
                );
                false
            }
        }
    }

    pub async fn record_violation(&self, meta: &MessageContext) -> bool {
        let Some(key) = escalation_key(meta) else {
            return false;
        };
        match self.tracker.record(&key).await {
            Ok(None) => false,
            Ok(Some(abuse::Outcome::Counted)) => true,
            Ok(Some(abuse::Outcome::Muted(duration))) => {
                tracing::warn!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    mute_duration = ?duration,
                    "guard_escalation_muted"
                );
                true
            }
            Err(error) => {
                self.metrics
                    .observe_guard_escalation_fail_open(EscalationStage::Record);
                tracing::warn!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    error = &error as &(dyn std::error::Error + 'static),
                    "guard_escalation_record_failed"
                );
                false
            }
        }
    }

    async fn own_question_caused(&self, meta: &MessageContext) -> bool {
        if !meta.thread_quote_prompt {
            return true;
        }
        let Some(own_prompt) = meta.own_question_prompt.as_deref() else {
            return false;
        };
        let checked = self
            .guard
            .check(
                own_prompt.to_owned(),
                Source::UserPrompt,
                Enforcement::Interactive,
            )
            .await;
        matches!(checked, Err(CheckError::Blocked(blocked)) if attributable_to_user(&blocked.error))
    }

    pub async fn handle_guard_failure<T: ReplyTransport>(
        &self,
        replies: &Replies<T>,
        meta: &MessageContext,
        error: &CheckError,
    ) {
        let CheckError::Blocked(blocked) = error else {
            self.metrics.count(Event::BotTemplateFailure);
            replies
                .send_message(
                    meta,
                    TEMPLATE_FAILED_KEY,
                    "send_guard_failure_message_failed",
                )
                .await;
            return;
        };
        self.metrics.count(Event::BotSafetyBlocked);
        self.metrics.count(Event::GuardBlock);
        log_guard_block(meta, &blocked.error);
        let policy = ReplyPolicy {
            effect_committed: attributable_to_user(&blocked.error)
                && self.own_question_caused(meta).await
                && self.record_violation(meta).await,
            ..ReplyPolicy::new("send_safety_block_message_failed")
        };
        replies
            .send_message_with_policy(meta, SAFETY_BLOCKED_KEY, policy)
            .await;
    }
}

fn log_guard_block(meta: &MessageContext, blocked: &BlockedError) {
    tracing::warn!(
        room = %meta.room_id,
        user_id = %log_ref(&meta.user_id),
        source = blocked.source.into_str(),
        score = blocked.score,
        threshold = blocked.threshold,
        families.count = blocked.families.len(),
        rules.count = blocked.rules.len(),
        "guard_block_detected"
    );
}
