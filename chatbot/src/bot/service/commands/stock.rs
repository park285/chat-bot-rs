use std::future::Future;
use std::sync::Arc;

use crate::bot::irisreply::{ReplyTransport, image_reply_command};
use crate::bot::service::command::CommandStage;
use crate::bot::service::reply::Replies;
use crate::bot::stock::{
    CardGenerator, Failure, GenerateError, MarketData, Resolution, SymbolResolver, validate_query,
};
use crate::bot::types::MessageContext;
use crate::inbox::Outcome;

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
    candidates
        .iter()
        .take(MAX_LISTED_CANDIDATES)
        .map(|candidate| {
            format!(
                "{} · {} ({})",
                candidate.name,
                candidate.symbol,
                candidate.market.as_str()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn admit_stock<T: ReplyTransport>(
    replies: &Replies<T>,
    configured: bool,
    meta: &MessageContext,
    prompt: &str,
) -> Result<String, Outcome> {
    let query = prompt.trim();
    let refusal = if query.is_empty() {
        ("bot.stock.usage", "send_stock_usage_failed")
    } else if validate_query(query).is_err() {
        ("bot.stock.invalid_query", "send_stock_invalid_query_failed")
    } else if !configured {
        ("bot.stock.disabled", "send_stock_disabled_failed")
    } else {
        return Ok(query.to_owned());
    };
    let (key, failure_log) = refusal;
    if replies.send_message(meta, key, failure_log).await {
        Err(Outcome::Success)
    } else {
        Err(Outcome::Failed)
    }
}

pub struct StockJob<'a, T, G> {
    pub replies: &'a Replies<T>,
    pub cards: &'a G,
}

impl<T: ReplyTransport, G: StockCards> StockJob<'_, T, G> {
    pub async fn run(&self, meta: &MessageContext, query: &str, stage: &CommandStage) -> Outcome {
        let replies = self.replies;
        let image = match self.cards.generate(query).await {
            Ok(image) => image,
            Err(error) => return reply_failure(replies, meta, &error).await,
        };
        let command = image_reply_command(meta, image.into(), CARD_MIME_TYPE.to_owned());
        stage.mark_side_effect();
        match replies.sender().send_images(&[command], None).await {
            Ok(()) => Outcome::Success,
            Err(error) => {
                tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "stock_command_delivery_failed");
                Outcome::Unknown
            }
        }
    }
}

async fn reply_failure<T: ReplyTransport>(
    replies: &Replies<T>,
    meta: &MessageContext,
    error: &GenerateError,
) -> Outcome {
    let failure = error.failure();
    tracing::warn!(error_class = failure.class(), room = %meta.room_id, "stock_cards_failed");
    let message = match failure {
        Failure::Ambiguous(ambiguous) => {
            let candidates = format_candidates(&ambiguous.candidates);
            replies.message(failure.message_key(), &[("Candidates", &candidates)])
        }
        _ => replies.message(failure.message_key(), &[]),
    };
    let policy = crate::bot::types::ReplyPolicy::new("send_stock_error_failed");
    let sent = replies.send_reply(meta, &message, "").await;
    if replies.settle(sent, meta, policy) {
        Outcome::Success
    } else {
        tracing::warn!(error = "send stock generation failure reply", room = %meta.room_id, "stock_command_delivery_failed");
        Outcome::Failed
    }
}
