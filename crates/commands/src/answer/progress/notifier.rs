use std::future::Future;
use std::time::{Duration, SystemTime};

use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_observability::Metrics;
use chatbot_observability::answermetrics::{FirstProgressObservation, FirstProgressOutcome};
use chatbot_session::messages::Catalog;
use tokio::time::{Instant, sleep, timeout_at};

use super::{NoticeTimes, outcome, sent_observation};

const FAILURE_LOG: &str = "send_stream_notify_failed";

tokio::task_local! {
    static NOTICE: ();
}

pub fn sending_notice() -> bool {
    NOTICE.try_get().is_ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Notice {
    key: &'static str,
    phase: &'static str,
}

const PROGRESS: Notice = Notice {
    key: "bot.notify.progress",
    phase: "progress",
};
const PROGRESS_EXTENDED: Notice = Notice {
    key: "bot.notify.progress_extended",
    phase: "progress_extended",
};

pub struct Notices<'a, R> {
    pub replier: &'a R,
    pub context: &'a MessageContext,
    pub messages: &'a Catalog,
    pub metrics: &'a Metrics,
    pub first: Duration,
    pub second: Duration,
    pub deadline: Instant,
}

struct FirstProgress<'a> {
    metrics: Option<&'a Metrics>,
    triggered: bool,
}

impl FirstProgress<'_> {
    fn finish(&mut self, observation: &FirstProgressObservation) {
        if let Some(metrics) = self.metrics.take() {
            metrics.observe_question_first_progress(observation);
        }
    }
}

impl Drop for FirstProgress<'_> {
    fn drop(&mut self) {
        self.finish(&outcome(FirstProgressOutcome::Canceled));
    }
}

impl<R: PolicyReplier> Notices<'_, R> {
    pub async fn around<F: Future>(self, work: F) -> F::Output {
        tokio::pin!(work);
        let mut first = FirstProgress {
            triggered: false,
            metrics: self
                .context
                .question_progress_eligible
                .then_some(self.metrics),
        };
        let result = tokio::select! {
            biased;
            output = &mut work => Some(output),
            _ = timeout_at(self.deadline, self.run(&mut first)) => None,
        };
        if !first.triggered {
            first.finish(&outcome(FirstProgressOutcome::NotTriggered));
        }
        drop(first);
        match result {
            Some(output) => output,
            None => work.await,
        }
    }

    async fn run(&self, first: &mut FirstProgress<'_>) {
        let notifier_started = SystemTime::now();
        sleep(self.first).await;
        if Instant::now() >= self.deadline {
            return;
        }
        first.triggered = true;
        first.finish(&self.first_notice(notifier_started).await);
        sleep(self.second.saturating_sub(self.first)).await;
        if Instant::now() < self.deadline {
            self.send(PROGRESS_EXTENDED).await;
        }
    }

    async fn first_notice(&self, notifier_started: SystemTime) -> FirstProgressObservation {
        let timer_fired = SystemTime::now();
        if self.send(PROGRESS).await {
            let times = NoticeTimes {
                notifier_started,
                timer_fired,
                confirmed: SystemTime::now(),
            };
            sent_observation(self.context, times)
        } else if Instant::now() >= self.deadline {
            outcome(FirstProgressOutcome::Canceled)
        } else {
            outcome(FirstProgressOutcome::SendFailed)
        }
    }

    async fn send(&self, notice: Notice) -> bool {
        let text = self.messages.get_in(&self.context.room_id, notice.key, &[]);
        let policy = ReplyPolicy {
            request_phase: notice.phase,
            ..ReplyPolicy::new(FAILURE_LOG)
        };
        let sent = NOTICE
            .scope(
                (),
                self.replier
                    .send_reply_with_policy(self.context, &text, policy),
            )
            .await;
        tracing::debug!(
            msg_key = notice.key,
            event = if sent { "sent" } else { "send_failed" },
            "stream_notify"
        );
        sent
    }
}
