use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use iris_client::RecentMessage;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::generate::Deadlines;
use super::loader::{MessageFilter, SelectedMessages, recent_messages_request, select_messages};
use super::prompt::{Candidate, newest_within_budget, source_messages};
use super::render_summary_reply;
use super::speaker_nicknames;
use crate::bot::chatstats::analytics::Analytics;
use crate::bot::chatstats::controller::{Controller, Runtime, policy};
use crate::bot::chatstats::cursor::{CursorUpdate, CursorWrite};
use crate::bot::chatstats::failure::{Failure, SummaryError, redacted};
use crate::bot::chatstats::{Scope, chat_id};
use crate::bot::profile::log_ref;
use crate::bot::types::{ChildJob, ExecutionLane, JobOutcome, MessageContext, ReplyPolicy};
use crate::config::SUMMARY;
use crate::inbox::{Outcome, Processing};
use crate::platform::errorchain::Chain;
use crate::storage::statedb::unix_ms;

const PROGRESS_KEY: &str = "bot.chat_summary.progress";
const EMPTY_KEY: &str = "bot.chat_summary.empty";
const CURSOR_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

enum Phase {
    Done,
    Failed(SummaryError),
    Delivered(CursorUpdate),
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
                    settler.settle(&meta, phase, outcome).await;
                    Outcome::from(outcome)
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

    async fn settle(&self, meta: &MessageContext, phase: Option<Phase>, outcome: JobOutcome) {
        match phase {
            Some(phase) => self.finish(meta, phase).await,
            None => {
                if let Some(failure) = interrupted(outcome) {
                    self.fail(meta, failure).await;
                }
            }
        }
    }

    async fn finish(&self, meta: &MessageContext, phase: Phase) {
        match phase {
            Phase::Done => {}
            Phase::Failed(error) => self.fail(meta, Failure::Summary(error)).await,
            Phase::Delivered(update) => self.store_cursor(meta, &update).await,
            Phase::Sending => {
                tracing::warn!(room = %meta.room_id, "chat_summary_final_send_interrupted");
            }
        }
    }

    async fn summary_phase(&self, meta: &MessageContext, delivering: &AtomicBool) -> Phase {
        let started = Instant::now();
        let deadlines = Deadlines {
            generation: started + self.summarizer.limits.generation_budget(),
            finish: started + self.summarizer.limits.timeout(),
        };
        let paid_work = self
            .runtime
            .acquire_paid_work(meta, ExecutionLane::Standard)
            .await;
        let Some(_paid_work) = paid_work else {
            return Phase::Done;
        };
        let progress = ReplyPolicy {
            request_phase: "summary-progress",
            ..policy("send_chat_summary_progress_failed")
        };
        let sent = self
            .runtime
            .send_reply_with_policy(meta, &self.catalog.get(PROGRESS_KEY, &[]), progress)
            .await;
        if !sent {
            return Phase::Done;
        }
        self.summarize_room(meta, deadlines, delivering)
            .await
            .unwrap_or_else(Phase::Failed)
    }

    async fn summarize_room(
        &self,
        meta: &MessageContext,
        deadlines: Deadlines,
        delivering: &AtomicBool,
    ) -> Result<Phase, SummaryError> {
        let room = chat_id(&meta.room_id).ok_or(SummaryError::InvalidRoomId)?;
        let scope = Scope::from_meta(meta);
        let selected = self.load_messages(meta, room, &scope).await?;
        if selected.messages.is_empty() {
            let empty = self.catalog.get(EMPTY_KEY, &[]);
            self.reply(meta, &empty, "send_empty_chat_summary_message_failed")
                .await;
            return Ok(Phase::Done);
        }
        let update = cursor_update(scope, &selected);
        let candidates = self.candidates(meta, room, &selected.messages).await;
        let summary = self
            .summarizer
            .summarize(&update.scope, candidates, deadlines)
            .await?;
        let reply = render_summary_reply(summary.messages, &summary.generated);
        delivering.store(true, Ordering::Release);
        Ok(self.deliver(meta, &reply, update).await)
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

    async fn deliver(&self, meta: &MessageContext, reply: &str, update: CursorUpdate) -> Phase {
        let summary = ReplyPolicy {
            request_phase: "summary",
            ..policy("send_chat_summary_final_failed")
        };
        if self
            .runtime
            .send_reply_with_policy(meta, reply, summary)
            .await
        {
            Phase::Delivered(update)
        } else {
            Phase::Done
        }
    }

    async fn load_messages(
        &self,
        meta: &MessageContext,
        room: i64,
        scope: &Scope,
    ) -> Result<SelectedMessages, SummaryError> {
        let after = self.stored_cursor(scope).await?;
        let now = unix_ms(SystemTime::now()).div_euclid(1000);
        let page = self
            .sources
            .analytics
            .recent_messages(&recent_messages_request(room, scope, now))
            .await
            .map_err(|source| SummaryError::Load(Box::new(source)))?;
        let progress = self.catalog.get(PROGRESS_KEY, &[]);
        let filter = MessageFilter {
            after,
            trigger_chat_log_id: &meta.chat_log_id,
            progress: &progress,
        };
        Ok(select_messages(page, filter, now))
    }

    async fn stored_cursor(&self, scope: &Scope) -> Result<i64, SummaryError> {
        self.summarizer
            .cursors
            .load(scope)
            .await
            .map(|cursor| cursor.filter(|cursor| *cursor > 0).unwrap_or_default())
            .map_err(|error| SummaryError::Cursor(Box::new(error)))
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

    async fn store_cursor(&self, meta: &MessageContext, update: &CursorUpdate) {
        let deadline = Instant::now() + CURSOR_WRITE_TIMEOUT;
        let stored = self.summarizer.cursors.write(update, deadline).await;
        if let Err(error) = stored {
            tracing::warn!(error = &error as &(dyn std::error::Error + 'static), operation = update.kind.as_str(), room = %meta.room_id, user_id = %log_ref(update.scope.user_id()), thread_id = %update.scope.thread_id(), "chat_summary_cursor_store_failed");
        }
    }
}
