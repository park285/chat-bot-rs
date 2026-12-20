use std::future::Future;
use std::time::{Duration, SystemTime};

use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_observability::Metrics;
use chatbot_observability::answermetrics::{FirstProgressObservation, FirstProgressOutcome};
use chatbot_platform::digest::log_ref;
use chatbot_session::messages::Catalog;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};

use super::{NoticeTimes, outcome, sent_observation};

const FAILURE_LOG: &str = "send_stream_notify_failed";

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
        let (done_sender, done) = watch::channel(false);
        let work = async move {
            let output = work.await;
            done_sender.send_replace(true);
            output
        };
        let (output, ()) = tokio::join!(work, self.run(done));
        output
    }

    async fn run(&self, mut done: watch::Receiver<bool>) {
        let mut first = FirstProgress {
            metrics: self
                .context
                .question_progress_eligible
                .then_some(self.metrics),
        };
        let observation = self.first_notice(&mut done).await;
        first.finish(&observation);
        if observation.outcome == FirstProgressOutcome::NotTriggered {
            return;
        }
        if self
            .wait(&mut done, self.second.saturating_sub(self.first))
            .await
            .is_none()
        {
            self.send(PROGRESS_EXTENDED).await;
        }
    }

    async fn first_notice(&self, done: &mut watch::Receiver<bool>) -> FirstProgressObservation {
        let notifier_started = SystemTime::now();
        if self.wait(done, self.first).await.is_some() {
            return outcome(FirstProgressOutcome::NotTriggered);
        }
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

    async fn wait(&self, done: &mut watch::Receiver<bool>, delay: Duration) -> Option<()> {
        let stopped = tokio::select! {
            biased;
            _ = done.wait_for(|finished| *finished) => true,
            () = sleep_until(self.deadline) => true,
            () = sleep(delay) => false,
        };
        (stopped || *done.borrow()).then_some(())
    }

    async fn send(&self, notice: Notice) -> bool {
        if Instant::now() >= self.deadline {
            self.log(notice, "skipped_ctx_done");
            return false;
        }
        let text = self.messages.get_in(&self.context.room_id, notice.key, &[]);
        let policy = ReplyPolicy {
            request_phase: notice.phase,
            failure_log: FAILURE_LOG,
            on_success: None,
            on_failure: None,
        };
        let sent = timeout_at(
            self.deadline,
            self.replier
                .send_reply_with_policy(self.context, &text, policy),
        )
        .await
        .unwrap_or(false);
        self.log(notice, if sent { "sent" } else { "send_failed" });
        sent
    }

    fn log(&self, notice: Notice, event: &'static str) {
        tracing::debug!(
            room = %self.context.room_id,
            user_id = %log_ref(&self.context.user_id),
            msg_key = notice.key,
            event,
            "stream_notify"
        );
    }
}
