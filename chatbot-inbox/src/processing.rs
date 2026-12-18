use std::mem;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use iris_client::webhook::Message;
use tokio::sync::oneshot::Receiver;

use super::outcome::Outcome;
use chatbot_state::storage::webhook_inbox::EffectClaim;

pub trait Dispatcher: Send + Sync + 'static {
    fn dispatch(&self, job: Job) -> impl Future<Output = ()> + Send;
}

#[derive(Clone, Debug)]
pub struct Job {
    pub message: Message,
    pub message_id: String,
    pub timing: ProcessingTiming,
    pub processing: Processing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessingTiming {
    pub admitted_at: SystemTime,
    pub started_at: SystemTime,
}

#[derive(Clone, Debug, Default)]
pub struct Processing(Arc<Mutex<Tracker>>);

#[derive(Debug, Default)]
struct Tracker {
    claim: Option<Arc<EffectClaim>>,
    cleanup_timeout: Option<Duration>,
    outcome: Outcome,
    children: Vec<Receiver<Outcome>>,
    sealed: bool,
    completed: bool,
}

#[derive(Debug)]
pub enum Finish {
    Done(Outcome),
    Join(Vec<Receiver<Outcome>>),
}

impl Processing {
    pub(super) fn for_claim(claim: Arc<EffectClaim>, cleanup_timeout: Duration) -> Self {
        Self(Arc::new(Mutex::new(Tracker {
            claim: Some(claim),
            cleanup_timeout: Some(cleanup_timeout),
            ..Tracker::default()
        })))
    }

    pub fn cleanup_timeout(&self) -> Option<Duration> {
        self.lock().cleanup_timeout
    }

    pub fn claim(&self) -> Option<Arc<EffectClaim>> {
        self.lock().claim.clone()
    }

    pub fn report(&self, outcome: Outcome) {
        let mut tracker = self.lock();
        if !tracker.completed {
            tracker.outcome = tracker.outcome.combine(outcome);
        }
    }

    pub fn defer(&self, child: Receiver<Outcome>) {
        let mut tracker = self.lock();
        if !tracker.sealed {
            tracker.children.push(child);
        }
    }

    pub(super) fn finish_parent(&self, outcome: Outcome) -> Finish {
        let mut tracker = self.lock();
        tracker.sealed = true;
        tracker.outcome = tracker.outcome.combine(outcome);
        if tracker.children.is_empty() {
            tracker.completed = true;
            Finish::Done(tracker.outcome)
        } else {
            Finish::Join(mem::take(&mut tracker.children))
        }
    }

    pub(super) async fn join(&self, children: Vec<Receiver<Outcome>>) -> Outcome {
        for child in children {
            self.report(child.await.unwrap_or(Outcome::Unknown));
        }
        let mut tracker = self.lock();
        tracker.completed = true;
        tracker.outcome
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reported(&self) -> Outcome {
        self.lock().outcome
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn settled(&self) -> Outcome {
        match self.finish_parent(Outcome::Success) {
            Finish::Done(outcome) => outcome,
            Finish::Join(children) => self.join(children).await,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Tracker> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
