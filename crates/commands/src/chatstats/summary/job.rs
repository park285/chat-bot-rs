use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use chatbot_features::types::{
    ChildJob, ExecutionLane, Finalization, JobOutcome, MessageContext, ReplyPolicy,
};
use chatbot_inbox::{Outcome, Processing};
use chatbot_platform::errorchain::Chain;
use chatbot_provider::config::SUMMARY;
use chatbot_state::storage::statedb::unix_ms;
use iris_client::RecentMessage;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::generate::Deadlines;
use super::loader::{MessageFilter, SelectedMessages, recent_messages_request, select_messages};
use super::prompt::{Candidate, newest_within_budget, source_messages};
use super::render_summary_reply;
use super::speaker_nicknames;
use crate::chatstats::analytics::Analytics;
use crate::chatstats::controller::{Controller, Runtime, policy};
use crate::chatstats::cursor::{
    CursorUpdate, CursorWrite, Delivery, DeliveryChange, NoticeSet, PendingDelivery, PriorNotices,
    Receipt, Resume,
};
use crate::chatstats::failure::{Failure, SummaryError, redacted};
use crate::chatstats::{Scope, chat_id};

const PROGRESS_KEY: &str = "bot.chat_summary.progress";
const EMPTY_KEY: &str = "bot.chat_summary.empty";
const CURSOR_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

struct SummaryJob<'a> {
    meta: &'a MessageContext,
    scope: Scope,
    delivery: Delivery,
    deadlines: Deadlines,
    delivering: &'a AtomicBool,
}

struct Notices {
    progress: String,
    empty: String,
    pending: String,
    prior: PriorNotices,
}

enum Phase {
    Done,
    Failed(SummaryError),
    Sent(Delivery, Receipt),
    Stopped(Outcome),
    Sending,
}

fn cursor_update(scope: Scope, selected: &SelectedMessages) -> CursorUpdate {
    CursorUpdate {
        scope,
        cursor: selected.cursor(),
        kind: if selected.rebase {
            CursorWrite::Rebase
        } else {
            CursorWrite::Advance
        },
    }
}

fn ended(phase: &mut oneshot::Receiver<Phase>, delivering: &AtomicBool) -> Option<Phase> {
    phase
        .try_recv()
        .ok()
        .or_else(|| delivering.load(Ordering::Acquire).then_some(Phase::Sending))
}

const fn interrupted(outcome: JobOutcome) -> Option<Failure> {
    match outcome {
        JobOutcome::Stale => Some(Failure::QueueAgeExceeded),
        JobOutcome::Panic => Some(Failure::Panicked),
        JobOutcome::Timeout => Some(Failure::TimedOut),
        JobOutcome::Canceled => Some(Failure::Canceled),
        JobOutcome::Success | JobOutcome::Rejected | JobOutcome::Shutdown => None,
    }
}

impl<R, A, L> Controller<R, A, L>
where
    R: Runtime + Send + 'static,
    A: Analytics + Send + 'static,
    L: Send + Sync + 'static,
{
    pub async fn handle_chat_summary(
        self: &Arc<Self>,
        processing: &Processing,
        meta: &MessageContext,
        lock: impl Send + 'static,
    ) {
        if !self
            .runtime
            .enqueue(processing, meta, self.summary_job(lock))
            .await
        {
            self.fail(meta, Failure::QueueFull).await;
        }
    }

    fn summary_job(self: &Arc<Self>, lock: impl Send + 'static) -> ChildJob {
        let (finished, mut phase) = oneshot::channel();
        let delivering = Arc::new(AtomicBool::new(false));
        let started_delivery = Arc::clone(&delivering);
        let worker = Arc::clone(self);
        let settler = Arc::clone(self);
        let limits = self.summarizer.limits;
        ChildJob {
            kind: SUMMARY,
            timeout: limits.timeout(),
            max_queue_age: limits.max_queue_age(),
            paid_work: None,
            run: Box::new(move |meta| Box::pin(worker.run(meta, finished, started_delivery))),
            settle: Box::new(move |meta, outcome| {
                Box::pin(async move {
                    let _lock = lock;
                    let phase = ended(&mut phase, &delivering);
                    settler.settle(&meta, phase, outcome).await
                })
            }),
        }
    }
}

impl<R: Runtime, A: Analytics, L: Sync> Controller<R, A, L> {
    async fn run(
        self: Arc<Self>,
        meta: MessageContext,
        finished: oneshot::Sender<Phase>,
        delivering: Arc<AtomicBool>,
    ) {
        let done = self.summary_phase(&meta, &delivering).await;
        if finished.send(done).is_err() {
            tracing::warn!(room = %meta.room_id, "chat_summary_settle_dropped");
        }
    }

    async fn settle(
        &self,
        meta: &MessageContext,
        phase: Option<Phase>,
        outcome: JobOutcome,
    ) -> Outcome {
        match phase {
            Some(Phase::Done) => {}
            Some(Phase::Failed(error)) => self.fail(meta, Failure::Summary(error)).await,
            Some(Phase::Stopped(stopped)) => return stopped,
            Some(Phase::Sent(delivery, receipt)) => {
                if let Err(outcome) = self.record_delivery(meta, &delivery, receipt).await {
                    return outcome;
                }
            }
            Some(Phase::Sending) => {
                tracing::warn!(room = %meta.room_id, "chat_summary_final_send_interrupted");
                return Outcome::Unknown;
            }
            None => {
                if let Some(failure) = interrupted(outcome) {
                    self.fail(meta, failure).await;
                }
            }
        }
        Outcome::from(outcome)
    }

    async fn record_delivery(
        &self,
        meta: &MessageContext,
        delivery: &Delivery,
        receipt: Receipt,
    ) -> Result<(), Outcome> {
        let limit = Instant::now() + CURSOR_WRITE_TIMEOUT;
        let deadline = Finalization::deadline().map_or(limit, |deadline| deadline.min(limit));
        let cursors = &self.summarizer.cursors;
        if let Err(error) = Finalization::commit(cursors.settle(
            delivery,
            DeliveryChange::Record(delivery.id.clone(), receipt),
            deadline,
        ))
        .await
        {
            tracing::warn!(%error, room = %meta.room_id, "chat_summary_confirmation_failed");
            if receipt == Receipt::Confirmed {
                return Err(Outcome::Unknown);
            }
        }
        if receipt == Receipt::Rejected {
            return Err(Outcome::Permanent);
        }
        if let Err(error) = Finalization::commit(cursors.settle(
            delivery,
            DeliveryChange::Apply(delivery.id.clone()),
            deadline,
        ))
        .await
        {
            tracing::warn!(%error, room = %meta.room_id, "chat_summary_cursor_store_failed");
            return Err(Outcome::Failed);
        }
        Ok(())
    }

    async fn summary_phase(&self, meta: &MessageContext, delivering: &AtomicBool) -> Phase {
        let started = Instant::now();
        let deadlines = Deadlines {
            generation: started + self.summarizer.limits.generation_budget(),
            finish: started + self.summarizer.limits.timeout(),
        };
        let Some(delivery) = Delivery::for_summary(meta) else {
            return Phase::Stopped(Outcome::Permanent);
        };
        let scope = Scope::from_meta(meta);
        match self
            .summarizer
            .cursors
            .resume(&delivery, &scope, deadlines.generation)
            .await
        {
            Ok(Resume::New) => {}
            Ok(Resume::Rejected) => return Phase::Stopped(Outcome::Permanent),
            Ok(Resume::Complete) => return Phase::Done,
            Ok(Resume::Unknown) => return Phase::Stopped(Outcome::Unknown),
            Err(error) => {
                tracing::warn!(%error, room = %meta.room_id, "chat_summary_recovery_failed");
                return Phase::Stopped(Outcome::Failed);
            }
        }
        let job = SummaryJob {
            meta,
            scope,
            delivery,
            deadlines,
            delivering,
        };
        self.run_summary(job).await
    }

    async fn run_summary(&self, job: SummaryJob<'_>) -> Phase {
        let meta = job.meta;
        let paid_work = self
            .runtime
            .acquire_paid_work(meta, ExecutionLane::Standard)
            .await;
        let Some(_paid_work) = paid_work else {
            return Phase::Done;
        };
        let notices = match self.notices(&job).await {
            Ok(notices) => notices,
            Err(error) => return Phase::Failed(error),
        };
        let progress = ReplyPolicy {
            request_phase: "summary-progress",
            ..policy("send_chat_summary_progress_failed")
        };
        let sent = self
            .runtime
            .send_reply_with_policy(meta, &notices.progress, progress)
            .await;
        if !sent {
            return Phase::Done;
        }
        self.summarize_room(job, &notices)
            .await
            .unwrap_or_else(Phase::Failed)
    }

    async fn notices(&self, job: &SummaryJob<'_>) -> Result<Notices, SummaryError> {
        let room = &job.meta.room_id;
        let progress = self.catalog.get_in(room, PROGRESS_KEY, &[]);
        let empty = self.catalog.get_in(room, EMPTY_KEY, &[]);
        let key = Failure::DeliveryPending.message_key(&self.catalog, room);
        let pending = self.catalog.get_in(room, key, &[]);
        let prior = self
            .summarizer
            .cursors
            .notices(
                room,
                NoticeSet::new(
                    [&progress, &empty, &pending],
                    self.catalog.initial_summary_notices(),
                ),
                job.deadlines.generation,
            )
            .await
            .map_err(|error| SummaryError::Cursor(Box::new(error)))?;
        Ok(Notices {
            progress,
            empty,
            pending,
            prior,
        })
    }

    async fn summarize_room(
        &self,
        job: SummaryJob<'_>,
        notices: &Notices,
    ) -> Result<Phase, SummaryError> {
        let meta = job.meta;
        let room = chat_id(&meta.room_id).ok_or(SummaryError::InvalidRoomId)?;
        let (selected, revision) = self.selection(&job, room, notices).await?;
        if let Some(stopped) = self
            .stop_before_generation(&job, &selected, revision, &notices.empty)
            .await?
        {
            return Ok(stopped);
        }
        let update = cursor_update(job.scope, &selected);
        let candidates = self.candidates(meta, room, &selected.messages).await;
        let prepared = self
            .summarizer
            .prepare(&update.scope, candidates, job.deadlines)
            .await?;
        if !self
            .runtime
            .begin_summary(meta, job.deadlines.generation)
            .await
        {
            return Ok(Phase::Stopped(Outcome::Failed));
        }
        let summary = self.summarizer.summarize(prepared, job.deadlines).await?;
        let reply = render_summary_reply(summary.messages, &summary.generated);
        let pending = PendingDelivery {
            delivery: job.delivery,
            update,
            revision,
        };
        let Some(delivery) = self
            .prepare_delivery(meta, pending, job.deadlines.finish)
            .await
        else {
            return Ok(Phase::Stopped(Outcome::Failed));
        };
        job.delivering.store(true, Ordering::Release);
        Ok(self.deliver(meta, &reply, delivery).await)
    }

    async fn stop_before_generation(
        &self,
        job: &SummaryJob<'_>,
        selected: &SelectedMessages,
        revision: i64,
        empty: &str,
    ) -> Result<Option<Phase>, SummaryError> {
        let meta = job.meta;
        if selected.messages.is_empty() {
            self.reply(meta, empty, "send_empty_chat_summary_message_failed")
                .await;
            return Ok(Some(Phase::Done));
        }
        if self
            .summarizer
            .cursors
            .sending_range(&job.scope, revision, selected)
            .await
            .map_err(|error| SummaryError::Cursor(Box::new(error)))?
        {
            self.fail(meta, Failure::DeliveryPending).await;
            return Ok(Some(Phase::Stopped(Outcome::Unknown)));
        }
        Ok(None)
    }

    async fn selection(
        &self,
        job: &SummaryJob<'_>,
        room: i64,
        notices: &Notices,
    ) -> Result<(SelectedMessages, i64), SummaryError> {
        let snapshot = self
            .summarizer
            .cursors
            .snapshot(&job.scope)
            .await
            .map_err(|error| SummaryError::Cursor(Box::new(error)))?
            .unwrap_or_default();
        let now = unix_ms(SystemTime::now()).div_euclid(1000);
        let page = self
            .sources
            .analytics
            .recent_messages(&recent_messages_request(room, &job.scope, now))
            .await
            .map_err(|source| SummaryError::Load(Box::new(source)))?;
        let filter = MessageFilter {
            after: snapshot.cursor.max(0),
            trigger_chat_log_id: &job.meta.chat_log_id,
            progress: &notices.progress,
        };
        let mut selected = select_messages(page, filter, now);
        selected.messages.retain(|message| {
            let text = message.message.trim();
            text != notices.empty.trim()
                && text != notices.pending.trim()
                && !notices.prior.contains(text, message.created_at)
        });
        Ok((selected, snapshot.revision))
    }

    async fn prepare_delivery(
        &self,
        meta: &MessageContext,
        pending: PendingDelivery,
        deadline: Instant,
    ) -> Option<Delivery> {
        match self.summarizer.cursors.prepare(pending, deadline).await {
            Ok(delivery) => Some(delivery),
            Err(error) => {
                tracing::warn!(%error, room = %meta.room_id, "chat_summary_prepare_failed");
                None
            }
        }
    }

    async fn candidates(
        &self,
        meta: &MessageContext,
        room: i64,
        messages: &[RecentMessage],
    ) -> Vec<Candidate> {
        let nicknames = self.summary_nicknames(meta, room, messages).await;
        let (candidates, dropped) = newest_within_budget(source_messages(messages, &nicknames));
        if dropped > 0 {
            tracing::info!(
                kept = candidates.len(),
                dropped,
                "chat_summary_input_bounded"
            );
        }
        candidates
    }

    async fn deliver(&self, meta: &MessageContext, reply: &str, delivery: Delivery) -> Phase {
        let summary = ReplyPolicy {
            request_phase: "summary",
            ..policy("send_chat_summary_final_failed")
        };
        match self.runtime.send_summary(meta, reply, summary).await {
            Outcome::Success => Phase::Sent(delivery, Receipt::Confirmed),
            Outcome::Permanent | Outcome::Failed => Phase::Sent(delivery, Receipt::Rejected),
            _ => Phase::Stopped(Outcome::Unknown),
        }
    }

    async fn summary_nicknames(
        &self,
        meta: &MessageContext,
        room: i64,
        messages: &[RecentMessage],
    ) -> HashMap<i64, String> {
        match self.sources.analytics.members(room).await {
            Ok(members) => speaker_nicknames(&members, messages),
            Err(error) => {
                let error = redacted(&Chain(&error));
                tracing::warn!(%error, room = %meta.room_id, "chat_summary_member_lookup_failed");
                HashMap::new()
            }
        }
    }
}
