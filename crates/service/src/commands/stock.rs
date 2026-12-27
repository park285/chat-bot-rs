use std::future::Future;
use std::sync::Arc;

use chatbot_features::irisreply::{ReplyTransport, image_reply_command};
use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_inbox::Outcome;
use chatbot_market::stock::{
    CardGenerator, Failure, GenerateError, MarketData, Resolution, SymbolResolver, validate_query,
};

use crate::command::CommandStage;
use crate::reply::{Replies, ReplyError};
use crate::scope::Attribution;

const CARD_MIME_TYPE: &str = "image/png";
const MAX_LISTED_CANDIDATES: usize = 5;

pub trait StockCards: Sync {
    fn generate(&self, query: &str) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send;
}

impl<R, D> StockCards for CardGenerator<R, D>
where
    R: SymbolResolver + Sync,
    D: MarketData + Sync,
{
    fn generate(&self, query: &str) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send {
        Self::generate(self, query)
    }
}

impl<T: StockCards + Send> StockCards for Arc<T> {
    fn generate(&self, query: &str) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send {
        T::generate(self, query)
    }
}

pub fn stock_context(meta: &MessageContext) -> MessageContext {
    MessageContext {
        thread_replies: Some(false),
        ..meta.clone()
    }
}

pub fn format_candidates(candidates: &[Resolution]) -> String {
    let mut listed = String::new();
    for candidate in candidates.iter().take(MAX_LISTED_CANDIDATES) {
        if !listed.is_empty() {
            listed.push('\n');
        }
        listed.push_str(&candidate.name);
        listed.push_str(" · ");
        listed.push_str(&candidate.symbol);
        listed.push_str(" (");
        listed.push_str(candidate.market.as_str());
        listed.push(')');
    }
    listed
}

pub async fn admit_stock<T: ReplyTransport>(
    replies: &Replies<T>,
    configured: bool,
    meta: &MessageContext,
    prompt: &str,
) -> Result<String, Outcome> {
    let query = prompt.trim();
    let (key, failure_log) = if query.is_empty() {
        ("bot.stock.usage", "send_stock_usage_failed")
    } else if validate_query(query).is_err() {
        ("bot.stock.invalid_query", "send_stock_invalid_query_failed")
    } else if !configured {
        ("bot.stock.disabled", "send_stock_disabled_failed")
    } else {
        return Ok(query.to_owned());
    };
    let message = replies.messages().get_in(&meta.room_id, key, &[]);
    Err(send_notice(replies, meta, &message, failure_log).await)
}

async fn send_notice<T: ReplyTransport>(
    replies: &Replies<T>,
    meta: &MessageContext,
    message: &str,
    failure_log: &'static str,
) -> Outcome {
    let policy = ReplyPolicy::new(failure_log);
    let result = replies
        .send_reply(meta, message, policy.request_phase)
        .await;
    let outcome = result
        .as_ref()
        .err()
        .map_or(Outcome::Success, ReplyError::outcome);
    replies.settle(result, meta, policy);
    outcome
}

pub struct StockJob<'a, T, G> {
    pub replies: &'a Replies<T>,
    pub cards: &'a G,
}

impl<T: ReplyTransport, G: StockCards> StockJob<'_, T, G> {
    pub async fn run(&self, meta: &MessageContext, query: &str, stage: &CommandStage) -> Outcome {
        let replies = self.replies;
        let generated = self.cards.generate(query).await;
        Attribution::Job(stage.clone())
            .scope(async {
                match generated {
                    Ok(image) => {
                        let command =
                            image_reply_command(meta, image.into(), CARD_MIME_TYPE.to_owned());
                        replies.send_command_image(meta, &command).await
                    }
                    Err(error) => reply_failure(replies, meta, &error).await,
                }
            })
            .await
    }
}

fn log_failure(meta: &MessageContext, error: &GenerateError, failure: Failure<'_>) {
    let cause = (!matches!(
        failure,
        Failure::NotFound | Failure::Ambiguous(_) | Failure::InsufficientData
    ))
    .then_some(error as &(dyn std::error::Error + 'static));
    tracing::warn!(error_class = failure.class(), error = cause, room = %meta.room_id, "stock_cards_failed");
}

async fn reply_failure<T: ReplyTransport>(
    replies: &Replies<T>,
    meta: &MessageContext,
    error: &GenerateError,
) -> Outcome {
    let failure = error.failure();
    log_failure(meta, error, failure);
    let message = match failure {
        Failure::Ambiguous(ambiguous) => {
            let candidates = format_candidates(&ambiguous.candidates);
            replies.messages().get_in(
                &meta.room_id,
                failure.message_key(),
                &[("Candidates", &candidates)],
            )
        }
        _ => replies
            .messages()
            .get_in(&meta.room_id, failure.message_key(), &[]),
    };
    let outcome = send_notice(replies, meta, &message, "send_stock_error_failed").await;
    if outcome != Outcome::Success {
        tracing::warn!(error = "send stock generation failure reply", room = %meta.room_id, "stock_command_delivery_failed");
    }
    outcome
}
