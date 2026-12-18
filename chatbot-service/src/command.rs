use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_features::types::JobOutcome;
use chatbot_inbox::Outcome;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Progress {
    #[default]
    Idle,
    SideEffect,
    ReplyStage,
}

#[derive(Debug, Default)]
struct Recorded {
    progress: Progress,
    reported: Outcome,
    receipts: Vec<tokio::sync::oneshot::Receiver<Outcome>>,
    cleanup_timeout: Option<Duration>,
}

#[derive(Clone, Debug, Default)]
pub struct CommandStage(Arc<Mutex<Recorded>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    Settled(Outcome),
    FailedBeforeWork,
}

impl CommandStage {
    pub(super) fn with_cleanup_timeout(timeout: Duration) -> Self {
        Self(Arc::new(Mutex::new(Recorded {
            cleanup_timeout: Some(timeout),
            ..Recorded::default()
        })))
    }

    fn recorded(&self) -> MutexGuard<'_, Recorded> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn advance(&self, progress: Progress) {
        let mut recorded = self.recorded();
        recorded.progress = recorded.progress.max(progress);
    }

    pub fn mark_side_effect(&self) {
        self.advance(Progress::SideEffect);
    }

    pub fn mark_reply_stage(&self) {
        self.advance(Progress::ReplyStage);
    }

    pub fn report(&self, outcome: Outcome) {
        let mut recorded = self.recorded();
        recorded.reported = recorded.reported.combine(outcome);
    }

    pub(super) fn defer_receipt(
        &self,
        receipt: tokio::sync::oneshot::Receiver<Outcome>,
    ) -> Option<Duration> {
        let mut recorded = self.recorded();
        recorded.receipts.push(receipt);
        recorded.cleanup_timeout
    }

    pub(super) async fn join_receipts(&self) {
        let receipts = std::mem::take(&mut self.recorded().receipts);
        for receipt in receipts {
            self.report(receipt.await.unwrap_or(Outcome::Unknown));
        }
    }

    pub fn reported(&self) -> Outcome {
        self.recorded().reported
    }

    pub fn settle(&self, outcome: JobOutcome) -> Settlement {
        let recorded = self.recorded();
        let settled = match (outcome, recorded.progress) {
            (JobOutcome::Timeout | JobOutcome::Panic, Progress::Idle) => {
                return Settlement::FailedBeforeWork;
            }
            (JobOutcome::Timeout, Progress::SideEffect) => Outcome::Unknown,
            (outcome, _) => outcome.into(),
        };
        Settlement::Settled(settled.combine(recorded.reported))
    }
}
