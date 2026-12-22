mod admission;
mod context;
mod interrupt;
mod outcomes;

use std::collections::HashSet;
use std::future::{Future, pending, ready};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_guard::promptguard::CheckError;
use chatbot_inbox::{Outcome, Processing};
use chatbot_media::ImageSource;
use chatbot_observability::Metrics;
use chatbot_openaicompat::fixture::{Reply, Server};
use chatbot_quota::Enforcer;
use chatbot_session::Session;
use chatbot_session::messages::Catalog;
use chatbot_session::prompt::Store;
use chatbot_state::testsupport::{TempState, guard};

use super::{Command, Controller, Parts, Runtime, Settings};
use crate::state::StateStore;
use crate::tests::support::fixture;
use chatbot_features::types::{
    ChildJob, ExecutionLane, GuardedImage, Handoff, ImageDownloadResult, ImageReplyCommand,
    JobFuture, JobOutcome, JobRuntime, LockScope, Locker, MessageContext, PaidWork, PolicyReplier,
    ReplyPolicy, ReplySender,
};

pub const PROMPT: &str = "보라색 고양이";
pub const USER: &str = "user";
pub const LIMIT: i64 = 5;
const WAIT: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(5);

const MESSAGES: &str = r#"
bot:
  draw:
    accepted: "accepted"
    edit_accepted: "edit accepted"
    failed: "failed"
    no_image: "no image"
    outcome_unknown: "unknown"
    quota_remaining: "remaining {Remaining}/{Limit}"
    quota_exceeded: "exceeded {Used}/{Limit}"
    quota_unavailable: "quota unavailable"
    usage: "usage"
  image:
    download_failed: "download failed"
  errors:
    safety_blocked: "blocked"
"#;

const PROMPTS: &str = r#"
image_generation:
  system: "Draw faithfully."
  edit_refresh_user: "Refresh\nPrevious:\n{previous}\nLatest:\n{latest}"
"#;

pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub type Finalized = (String, String);
type Queued = (MessageContext, ChildJob);
pub type Upload = Result<ImageDownloadResult, String>;

pub struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct Fake {
    pub replies: Mutex<Vec<String>>,
    pub images: Mutex<Vec<ImageReplyCommand>>,
    pub finalized: Mutex<Vec<Finalized>>,
    pub jobs: Mutex<Vec<Queued>>,
    pub guard_failures: AtomicUsize,
    pub held: Arc<AtomicUsize>,
    pub reject: AtomicBool,
    pub hang_finalize: AtomicBool,
    pub hang_mention: AtomicBool,
    pub session: Mutex<Option<Session>>,
    pub session_error: AtomicBool,
    pub upload: Mutex<Option<Upload>>,
}

impl PolicyReplier for Fake {
    fn send_reply_with_policy(
        &self,
        _context: &MessageContext,
        message: &str,
        _policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        locked(&self.replies).push(message.to_owned());
        ready(true)
    }
}

impl JobRuntime for Fake {
    fn acquire_paid_work(
        &self,
        _meta: &MessageContext,
        _lane: ExecutionLane,
    ) -> impl Future<Output = Option<PaidWork>> + Send {
        ready(Some(PaidWork::new(())))
    }

    fn enqueue(
        &self,
        _processing: &Processing,
        meta: &MessageContext,
        job: ChildJob,
    ) -> impl Future<Output = bool> + Send {
        locked(&self.jobs).push((meta.clone(), job));
        ready(!self.reject.load(Ordering::SeqCst))
    }
}

impl ReplySender for Fake {
    type Error = std::convert::Infallible;

    async fn send_guarded_image(
        &self,
        handoff: Handoff<'_, ImageReplyCommand>,
    ) -> GuardedImage<std::convert::Infallible> {
        if let Some(guard) = handoff.guard
            && !guard.permits().await
        {
            return None;
        }
        locked(&self.images).push(handoff.command);
        Some(Ok(()))
    }
}

impl Locker for Fake {
    type Guard = Held;

    fn acquire_lock(
        &self,
        _context: &MessageContext,
        _scope: LockScope,
        _ttl: Duration,
    ) -> impl Future<Output = Option<Held>> + Send {
        self.held.fetch_add(1, Ordering::SeqCst);
        ready(Some(Held(Arc::clone(&self.held))))
    }
}

impl Runtime for Fake {
    type LoadError = std::io::Error;
    type SessionError = std::io::Error;

    fn resolve_session(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Option<MessageContext>> + Send {
        ready(Some(MessageContext {
            active_session_id: "session-1".to_owned(),
            ..context.clone()
        }))
    }

    fn session(
        &self,
        _session_id: &str,
    ) -> impl Future<Output = Result<Option<Session>, Self::SessionError>> + Send {
        ready(if self.session_error.load(Ordering::SeqCst) {
            Err(std::io::Error::other("session read failed"))
        } else {
            Ok(locked(&self.session).clone())
        })
    }

    fn load_image(
        &self,
        _context: &MessageContext,
        _source: &ImageSource,
    ) -> impl Future<Output = Result<ImageDownloadResult, std::io::Error>> + Send {
        ready(
            locked(&self.upload)
                .clone()
                .unwrap_or_else(|| Err("no upload".to_owned()))
                .map_err(std::io::Error::other),
        )
    }

    fn send_mention(&self, _context: &MessageContext) -> impl Future<Output = ()> + Send {
        locked(&self.replies).push("mention".to_owned());
        let hang = self.hang_mention.load(Ordering::SeqCst);
        async move {
            if hang {
                pending::<()>().await;
            }
        }
    }

    fn finalize_draw(&self, turn: super::DrawTurn) -> impl Future<Output = bool> + Send {
        locked(&self.finalized).push((turn.prompt, turn.answer));
        let hang = self.hang_finalize.load(Ordering::SeqCst);
        async move {
            if hang {
                pending::<()>().await;
            }
            true
        }
    }
}

pub fn context() -> MessageContext {
    MessageContext {
        room_id: "room".to_owned(),
        user_id: USER.to_owned(),
        canonical_message_id: "message-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        observed_thread_id: "thread-1".to_owned(),
        active_session_id: "session-1".to_owned(),
        ..MessageContext::default()
    }
}

pub fn settings() -> Settings {
    Settings {
        job_timeout: Duration::from_secs(30),
        max_queue_age: Duration::from_secs(30),
        quota_lease: Duration::from_secs(120),
        ask_lock_timeout: Duration::from_secs(5),
        image_lock_timeout: Duration::from_secs(5),
        primary_timeout: Duration::from_secs(20),
        cleanup_reserve: Duration::from_secs(1),
        exempt_rooms: HashSet::new(),
        exempt_users: HashSet::new(),
    }
}

pub async fn advance(run: &mut JobFuture<()>, reached: impl Fn() -> bool) -> bool {
    while !reached() {
        if tokio::time::timeout(STEP, &mut *run).await.is_ok() {
            return false;
        }
    }
    true
}

pub struct Harness {
    pub state: TempState,
    pub server: Server,
    pub controller: Arc<Controller<Fake>>,
    pub quota: Arc<Enforcer>,
}

impl Harness {
    pub async fn new(replies: Vec<Reply>) -> Self {
        Self::with(replies, Fake::default()).await
    }

    pub async fn with(replies: Vec<Reply>, fake: Fake) -> Self {
        Self::configured(replies, fake, settings()).await
    }

    pub async fn configured(replies: Vec<Reply>, fake: Fake, settings: Settings) -> Self {
        let state = TempState::open().await;
        let (server, creator) = fixture(1, replies).await;
        let quota = Arc::new(Enforcer::new(Arc::clone(&state.db), LIMIT));
        let parts = Parts {
            creator: Arc::new(creator),
            states: StateStore::new(Arc::clone(&state.db)),
            quota: Arc::clone(&quota),
            prompts: Arc::new(Store::from_yaml(PROMPTS).expect("prompts")),
            guard: guard(true, None),
            messages: Arc::new(Catalog::from_yaml(MESSAGES).expect("messages")),
            metrics: Arc::new(Metrics::default()),
        };
        let controller = Controller::new(parts, settings, fake).expect("controller");
        Self {
            state,
            server,
            controller: Arc::new(controller),
            quota,
        }
    }

    pub fn fake(&self) -> &Fake {
        &self.controller.runtime
    }

    pub async fn submit(&self, base: super::Base) -> Processing {
        self.send(&context(), PROMPT, base).await
    }

    pub async fn send(
        &self,
        context: &MessageContext,
        prompt: &str,
        base: super::Base,
    ) -> Processing {
        let processing = Processing::default();
        let command = Command {
            prompt: prompt.to_owned(),
            base,
        };
        self.controller.handle(&processing, context, command).await;
        processing
    }

    pub fn take_job(&self) -> Queued {
        locked(&self.fake().jobs).pop().expect("queued job")
    }

    pub async fn complete(&self) -> Outcome {
        let (meta, job) = self.take_job();
        (job.run)(meta.clone()).await;
        (job.settle)(meta, JobOutcome::Success).await
    }

    pub async fn interrupt_when(&self, reached: impl Fn() -> bool, outcome: JobOutcome) -> Outcome {
        let (meta, job) = self.take_job();
        let mut run = (job.run)(meta.clone());
        let waited = tokio::time::timeout(WAIT, advance(&mut run, reached)).await;
        assert_eq!(waited, Ok(true), "run must stop at the interruption point");
        drop(run);
        (job.settle)(meta, outcome).await
    }

    pub fn replies(&self) -> Vec<String> {
        std::mem::take(&mut *locked(&self.fake().replies))
    }

    pub async fn used(&self) -> i64 {
        self.quota.snapshot(USER).await.expect("snapshot").used
    }

    pub async fn close(self) {
        self.state.close().await;
    }
}

impl chatbot_features::types::GuardReporter for Fake {
    fn guard_failure(
        &self,
        _context: &MessageContext,
        _error: &CheckError,
    ) -> impl Future<Output = ()> + Send {
        self.guard_failures.fetch_add(1, Ordering::SeqCst);
        ready(())
    }
}

impl chatbot_features::types::QueueNotifier for Fake {
    fn notify_queue_full(
        &self,
        _context: &MessageContext,
        message_key: &'static str,
        _failure_log: &'static str,
    ) -> impl Future<Output = ()> + Send {
        locked(&self.replies).push(message_key.to_owned());
        ready(())
    }
}
