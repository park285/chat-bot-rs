use std::array;
use std::sync::atomic::{AtomicU64, Ordering};

use iris_client::webhook::SignatureVersionDiagnostics;

use super::text::{self, Family};
use crate::analytics::TokenUsage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    BotAskAccepted,
    BotIgnored,
    BotUsageReply,
    QuestionHelpCardsThrottled,
    GuardReview,
    GuardBlock,
    BotSafetyBlocked,
    BotTemplateFailure,
    BotGenerationFailure,
    BotReplyFailure,
    BotAnswerReply,
    BotAlreadyProcessing,
    BotSessionAppendFailure,
    IrisWebhookRouteRejected,
    KakaoFeedEvent,
    CommandQueueFull,
    QuestionUsagePruneSaturated,
    ThreadReferenceRefused,
    ThreadReferenceSessionFallback,
}

impl Event {
    pub const ALL: [Self; 19] = [
        Self::BotAskAccepted,
        Self::BotIgnored,
        Self::BotUsageReply,
        Self::QuestionHelpCardsThrottled,
        Self::GuardReview,
        Self::GuardBlock,
        Self::BotSafetyBlocked,
        Self::BotTemplateFailure,
        Self::BotGenerationFailure,
        Self::BotReplyFailure,
        Self::BotAnswerReply,
        Self::BotAlreadyProcessing,
        Self::BotSessionAppendFailure,
        Self::IrisWebhookRouteRejected,
        Self::KakaoFeedEvent,
        Self::CommandQueueFull,
        Self::QuestionUsagePruneSaturated,
        Self::ThreadReferenceRefused,
        Self::ThreadReferenceSessionFallback,
    ];

    const fn family(self) -> Family {
        EVENT_FAMILIES[self as usize]
    }
}

const EVENT_FAMILIES: [Family; Event::ALL.len()] = [
    Family::counter(
        "chat_bot_bot_ask_accepted_total",
        "Total number of messages accepted by the !질문 parser.",
    ),
    Family::counter(
        "chat_bot_bot_ignored_total",
        "Total number of inbound messages ignored because they do not match !질문.",
    ),
    Family::counter(
        "chat_bot_bot_usage_replies_total",
        "Total number of usage replies sent for empty !질문 commands.",
    ),
    Family::counter(
        "chat_bot_question_help_cards_throttled_total",
        "Total number of question help card batches replaced with plaintext by the fixed-window limiter.",
    ),
    Family::counter(
        "chat_bot_guard_reviews_total",
        "Total number of inputs flagged for non-blocking guard review.",
    ),
    Family::counter(
        "chat_bot_guard_blocks_total",
        "Total number of inputs blocked by the injection guard.",
    ),
    Family::counter(
        "chat_bot_bot_safety_blocked_total",
        "Total number of prompts blocked by the guard.",
    ),
    Family::counter(
        "chat_bot_bot_template_failures_total",
        "Total number of template rendering or guard failure fallbacks.",
    ),
    Family::counter(
        "chat_bot_bot_generation_failures_total",
        "Total number of generation failures returned by the LLM provider.",
    ),
    Family::counter(
        "chat_bot_bot_reply_failures_total",
        "Total number of stored answer delivery failures to Iris (answer parts and artifact files).",
    ),
    Family::counter(
        "chat_bot_bot_answer_replies_total",
        "Total number of successful answer replies sent back to Iris.",
    ),
    Family::counter(
        "chat_bot_bot_already_processing_total",
        "Total number of ask requests rejected because the user already has an active question.",
    ),
    Family::counter(
        "chat_bot_bot_session_append_failures_total",
        "Total number of session-history append failures after a reply was already sent.",
    ),
    Family::counter(
        "chat_bot_iris_webhook_route_rejected_total",
        "Total number of Iris webhooks rejected because their route is not owned by ChatBotRs.",
    ),
    Family::counter(
        "chat_bot_kakao_feed_event_total",
        "Total number of kakao_feed typed events accepted on the primary route (rejected feeds count only in iris_webhook_route_rejected_total).",
    ),
    Family::counter(
        "chat_bot_command_queue_full_total",
        "Total number of command jobs dropped because the command pool queue was full.",
    ),
    Family::counter(
        "chat_bot_question_usage_prune_saturated_total",
        "Total number of question usage prune passes that exhausted the bounded batch allowance.",
    ),
    Family::counter(
        "chat_bot_thread_reference_refused_total",
        "Total number of thread questions refused because the thread source was unavailable and the asker had no session in the thread.",
    ),
    Family::counter(
        "chat_bot_thread_reference_session_fallback_total",
        "Total number of thread questions answered from the asker's own thread session because the thread source was unavailable.",
    ),
];

const TOKENS: [Family; 3] = [
    Family::counter(
        "chat_bot_llm_input_tokens_total",
        "Total input tokens sent to the LLM for answer generation.",
    ),
    Family::counter(
        "chat_bot_llm_cached_input_tokens_total",
        "Input tokens served from the LLM prompt cache (subset of llm_input_tokens_total).",
    ),
    Family::counter(
        "chat_bot_llm_cache_write_tokens_total",
        "Input tokens written to the LLM prompt cache (billed at the cache-write rate on GPT-5.6+).",
    ),
];

const SIGNATURES: [Family; 3] = [
    Family::counter(
        "chat_bot_webhook_signature_v3_validated_total",
        "Total webhook signature v3 requests whose HMAC comparison succeeded.",
    ),
    Family::counter(
        "chat_bot_webhook_signature_unknown_rejected_total",
        "Total webhook requests rejected for an unknown signature version.",
    ),
    Family::counter(
        "chat_bot_webhook_signature_malformed_rejected_total",
        "Total webhook requests rejected for a malformed signature version.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawOutcome {
    Accepted,
    QueueFull,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawCounters {
    pub accepted: u64,
    pub queue_full: u64,
}

pub struct Counters {
    events: [AtomicU64; Event::ALL.len()],
    tokens: [AtomicU64; TOKENS.len()],
    draws: [AtomicU64; 2],
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            events: array::from_fn(|_| AtomicU64::new(0)),
            tokens: array::from_fn(|_| AtomicU64::new(0)),
            draws: array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl Counters {
    pub fn count(&self, event: Event) {
        self.events[event as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_tokens(&self, usage: &TokenUsage) {
        let observed = [usage.input, usage.cached_input, usage.cache_write];
        for (counter, tokens) in self.tokens.iter().zip(observed) {
            if let Ok(tokens @ 1..) = u64::try_from(tokens) {
                counter.fetch_add(tokens, Ordering::Relaxed);
            }
        }
    }

    pub fn draw(&self, outcome: DrawOutcome) {
        self.draws[outcome as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn draw_counters(&self) -> DrawCounters {
        DrawCounters {
            accepted: self.draws[DrawOutcome::Accepted as usize].load(Ordering::Relaxed),
            queue_full: self.draws[DrawOutcome::QueueFull as usize].load(Ordering::Relaxed),
        }
    }

    pub fn write(&self, out: &mut String, signatures: SignatureVersionDiagnostics) {
        for (event, counter) in Event::ALL.into_iter().zip(&self.events) {
            text::counter(out, &event.family(), counter.load(Ordering::Relaxed));
        }
        for (family, counter) in TOKENS.iter().zip(&self.tokens) {
            text::counter(out, family, counter.load(Ordering::Relaxed));
        }
        let signatures = [
            signatures.v3_validated,
            signatures.unknown_rejected,
            signatures.malformed_rejected,
        ];
        for (family, value) in SIGNATURES.iter().zip(signatures) {
            text::counter(out, family, value);
        }
    }
}
