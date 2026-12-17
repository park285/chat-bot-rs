use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{ExecutionLane, MessageContext, PaidWork};
use chatbot_platform::digest::log_ref;
use chatbot_platform::observability::Event;

use super::{Limiter, PaidWorkError, partition_for};
use crate::reply::Replies;

const ALREADY_PROCESSING_KEY: &str = "bot.errors.already_processing";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Contention { notified: bool },
    Invariant,
}

impl Limiter {
    pub async fn admit<T: ReplyTransport>(
        &self,
        replies: &Replies<T>,
        meta: &MessageContext,
        lane: ExecutionLane,
    ) -> Result<PaidWork, Refusal> {
        let acquired = match partition_for(meta, lane) {
            Ok(partition) => self.acquire(&partition).await,
            Err(error) => Err(error),
        };
        match acquired {
            Ok(paid_work) => Ok(paid_work),
            Err(error) if error.is_contention() => {
                Err(contention(replies, meta, lane, error).await)
            }
            Err(error) => {
                tracing::error!(
                    user_id = %log_ref(meta.user_id.trim()),
                    lane = lane.as_str(),
                    error = &error as &(dyn std::error::Error + 'static),
                    "bot_paid_work_partition_failed"
                );
                Err(Refusal::Invariant)
            }
        }
    }
}

async fn contention<T: ReplyTransport>(
    replies: &Replies<T>,
    meta: &MessageContext,
    lane: ExecutionLane,
    error: PaidWorkError,
) -> Refusal {
    tracing::info!(
        user_id = %log_ref(meta.user_id.trim()),
        lane = lane.as_str(),
        error = &error as &(dyn std::error::Error + 'static),
        "bot_paid_work_admission_rejected"
    );
    replies.metrics().count(Event::BotAlreadyProcessing);
    let notified = replies
        .send_message(
            meta,
            ALREADY_PROCESSING_KEY,
            "send_paid_work_admission_message_failed",
        )
        .await;
    Refusal::Contention { notified }
}
