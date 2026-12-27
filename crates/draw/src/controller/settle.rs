use std::sync::{Arc, Mutex, PoisonError};

use chatbot_inbox::Outcome;
use chatbot_media::profile::log_ref;
use chatbot_observability::Event;
use chatbot_quota::{DrawOperation, DrawOutcome};

use super::{Controller, FAILED, Notice, Runtime};
use chatbot_features::types::{Finalization, JobOutcome, MessageContext};

pub(super) const SAFETY_BLOCKED: Notice = Notice::new(
    "bot.errors.safety_blocked",
    "send_safety_block_message_failed",
);
pub(super) const NO_IMAGE: Notice =
    Notice::new("bot.draw.no_image", "send_draw_no_image_message_failed");
pub(super) const OUTCOME_UNKNOWN: Notice = Notice {
    phase: "draw-outcome-unknown",
    ..Notice::new(
        "bot.draw.outcome_unknown",
        "send_draw_unknown_message_failed",
    )
};
const REMAINING_KEY: &str = "bot.draw.quota_remaining";
const REMAINING: Notice = Notice {
    phase: "draw-quota",
    ..Notice::new(REMAINING_KEY, "send_draw_quota_remaining_message_failed")
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Finish {
    outcome: DrawOutcome,
    notice: Option<Notice>,
}

impl Finish {
    pub(super) const fn refunded() -> Self {
        Self {
            outcome: DrawOutcome::Released,
            notice: Some(FAILED),
        }
    }

    pub(super) const fn unknown() -> Self {
        Self {
            outcome: DrawOutcome::Unknown,
            notice: None,
        }
    }

    pub(super) const fn failed(notice: Notice) -> Self {
        Self {
            outcome: DrawOutcome::Failed,
            notice: Some(notice),
        }
    }

    pub(super) const fn delivered() -> Self {
        Self {
            outcome: DrawOutcome::HandoffCompleted,
            notice: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Queued,
    Started,
    ProviderRequested,
    Done(Finish),
}

#[derive(Clone, Default)]
pub(super) struct Cell(Arc<Mutex<Stage>>);

pub(super) struct Ticket {
    pub(super) operation: DrawOperation,
    pub(super) cell: Cell,
}

impl Cell {
    pub(super) fn set(&self, stage: Stage) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = stage;
    }

    fn get(&self) -> Stage {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<R: Runtime> Controller<R> {
    pub(super) async fn settle(
        &self,
        meta: &MessageContext,
        ticket: &Ticket,
        outcome: JobOutcome,
    ) -> Outcome {
        let stage = ticket.cell.get();
        self.observe_interruption(meta, outcome);
        let finish = settled(stage, outcome);
        let (landed, remaining) = self
            .finish_operation(&ticket.operation, finish.outcome)
            .await;
        let (notice, remaining) = settlement_feedback(stage, finish, landed, remaining);
        let mut untold = notice.is_some();
        if Finalization::deadline().is_none_or(|deadline| tokio::time::Instant::now() < deadline) {
            if let Some(notice) = notice {
                untold = !self.say(meta, notice).await;
            }
            self.remaining(meta, remaining).await;
        }
        reported(stage, landed, untold, outcome)
    }

    fn observe_interruption(&self, meta: &MessageContext, outcome: JobOutcome) {
        let metrics = &self.parts.metrics;
        match outcome {
            JobOutcome::Panic => metrics.count(Event::BotGenerationFailure),
            JobOutcome::Rejected => {
                metrics.observe_draw(chatbot_observability::DrawOutcome::QueueFull);
                tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), "draw_queue_full");
            }
            _ => {}
        }
    }

    async fn finish_operation(
        &self,
        operation: &DrawOperation,
        outcome: DrawOutcome,
    ) -> (DrawOutcome, Option<i64>) {
        let write = self
            .parts
            .quota
            .finish_draw(operation, outcome, Finalization::deadline());
        match Finalization::commit(write).await {
            Ok(()) => (outcome, operation.remaining),
            Err(error) => {
                tracing::error!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "draw_operation_finalize_failed"
                );
                let remaining = match outcome {
                    DrawOutcome::Released | DrawOutcome::Unknown => None,
                    DrawOutcome::HandoffCompleted | DrawOutcome::Failed => operation.remaining,
                };
                (DrawOutcome::Unknown, remaining)
            }
        }
    }

    async fn remaining(&self, meta: &MessageContext, remaining: Option<i64>) {
        let Some(remaining) = remaining else {
            return;
        };
        let limit = self.parts.quota.limit();
        let message = self.parts.messages.get_in(
            &meta.room_id,
            REMAINING_KEY,
            &[("Remaining", &remaining), ("Limit", &limit)],
        );
        self.runtime
            .send_reply_with_policy(meta, &message, REMAINING.policy())
            .await;
    }
}

const fn settled(stage: Stage, outcome: JobOutcome) -> Finish {
    match stage {
        Stage::Queued | Stage::Started => Finish {
            outcome: DrawOutcome::Released,
            notice: interruption_notice(outcome),
        },
        Stage::ProviderRequested => Finish::unknown(),
        Stage::Done(finish) => finish,
    }
}

const fn interruption_notice(outcome: JobOutcome) -> Option<Notice> {
    match outcome {
        JobOutcome::Panic | JobOutcome::Stale | JobOutcome::Timeout | JobOutcome::Canceled => {
            Some(FAILED)
        }
        JobOutcome::Success | JobOutcome::Rejected | JobOutcome::Shutdown => None,
    }
}

fn reported(stage: Stage, landed: DrawOutcome, untold: bool, outcome: JobOutcome) -> Outcome {
    match stage {
        _ if landed == DrawOutcome::Unknown => Outcome::Unknown,
        Stage::Done(_) if untold && landed == DrawOutcome::Failed => Outcome::Permanent,
        Stage::Done(_) => Outcome::Success,
        Stage::Queued | Stage::Started | Stage::ProviderRequested => Outcome::from(outcome),
    }
}

fn settlement_feedback(
    stage: Stage,
    finish: Finish,
    landed: DrawOutcome,
    remaining: Option<i64>,
) -> (Option<Notice>, Option<i64>) {
    let notice =
        if landed == DrawOutcome::Unknown && finish.outcome != DrawOutcome::HandoffCompleted {
            Some(OUTCOME_UNKNOWN)
        } else {
            finish.notice
        };
    let announce_remaining = match stage {
        Stage::Queued => false,
        Stage::Started => notice.is_some(),
        Stage::ProviderRequested | Stage::Done(_) => true,
    };
    let remaining = announce_remaining
        .then_some(remaining)
        .flatten()
        .map(|left| left + i64::from(landed == DrawOutcome::Released));
    (notice, remaining)
}
