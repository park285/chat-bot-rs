use std::time::SystemTime;

use super::diagnostics::TransitionLabel;
use super::outcome::Outcome;
use super::shared::{Shared, WORKER_KIND, deadline_after};
use crate::storage::webhook_inbox::{DeadReason, Error, Item, Settlement, Transition};

impl Shared {
    pub(super) async fn finalize(
        &self,
        item: &Item,
        outcome: Outcome,
        handler_ran: bool,
    ) -> Outcome {
        let permit = self.finalizers.acquire().await;
        let settlement = self.settlement(item, outcome, handler_ran);
        let deadline = deadline_after(self.settings.cleanup_timeout);
        let result = self.repo.settle(item, settlement, deadline).await;
        drop(permit);
        let outcome = match result {
            Ok(Transition::Dead(DeadReason::OutcomeUnknown)) if handler_ran => Outcome::Unknown,
            Ok(Transition::Dead(DeadReason::Permanent)) if handler_ran => Outcome::Permanent,
            _ => outcome,
        };
        self.log_finalize(item, outcome, &result);
        self.record_finalize(outcome, &result);
        if result.is_ok() {
            self.wake.notify_one();
            outcome
        } else {
            Outcome::Unknown
        }
    }

    pub(super) async fn discard_stale(&self, item: &Item) {
        let deadline = deadline_after(self.settings.cleanup_timeout);
        let result = self
            .repo
            .settle(item, Settlement::StaleClaim, deadline)
            .await;
        if let Err(error) = &result
            && !self.quiet(error)
        {
            tracing::warn!(
                inbox_id = item.id,
                error = error as &(dyn std::error::Error + 'static),
                "webhook_inbox_mark_stale_failed"
            );
        }
        self.record_transition(&result);
        if result.is_ok() {
            self.wake.notify_one();
        }
    }

    fn settlement(&self, item: &Item, outcome: Outcome, handler_ran: bool) -> Settlement<'static> {
        let available_at = SystemTime::now() + self.settings.retry_delay(item.attempts);
        match outcome {
            Outcome::Success => Settlement::Succeeded,
            Outcome::Stale => Settlement::StaleClaim,
            Outcome::Rejected | Outcome::Shutdown if !handler_ran => {
                Settlement::Unattempted { available_at }
            }
            _ => Settlement::Retry {
                detail: outcome.as_str(),
                available_at,
                max_attempts: i64::from(self.settings.max_attempts),
                terminal: outcome.dead_reason(),
            },
        }
    }

    fn log_finalize(&self, item: &Item, outcome: Outcome, result: &Result<Transition, Error>) {
        match result {
            Ok(Transition::Dead(reason)) => tracing::warn!(
                inbox_id = item.id,
                reason = reason.as_str(),
                attempts = item.attempts,
                "webhook_inbox_dead_letter"
            ),
            Ok(_) => {}
            Err(error) if error.is_interrupted() => tracing::warn!(
                kind = WORKER_KIND,
                outcome = outcome.as_str(),
                "managed_worker_finalize_timed_out"
            ),
            Err(error) if self.quiet(error) => {}
            Err(error) => tracing::error!(
                inbox_id = item.id,
                outcome = outcome.as_str(),
                transition = TransitionLabel::of(error).as_str(),
                error = error as &(dyn std::error::Error + 'static),
                "webhook_inbox_finalize_failed"
            ),
        }
    }
}
