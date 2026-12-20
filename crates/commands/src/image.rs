pub mod observed;

mod download;
mod job;
mod lookup;
mod route;

#[cfg(test)]
mod tests;

use chatbot_media::{Assembler, ChunkFetcher, ContentTypeError, DownloadError, DownloadLimit};

use chatbot_features::types::{
    GuardReporter, ImageDownloadResult, JobOutcome, JobRuntime, Locker, MessageContext,
    PolicyReplier, QueueNotifier, ReplyPolicy,
};
use chatbot_guard::promptguard::BlockingGuard;
use chatbot_inbox::{Outcome, Processing};
use chatbot_observability::{Event, Metrics};
use chatbot_session::messages::Catalog;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

pub use download::{Failure, SourceKind};
pub use route::{Incoming, Intent, Origin, Sources, url_sources};

use self::observed::StateStore;
use crate::answer::{Ask, ImagePreparation};

pub const DEPENDENCY_TIMEOUT: Duration = Duration::from_secs(10);
pub const JOB_KIND: &str = "image";
pub const QUEUE_FULL_KEY: &str = "bot.errors.queue_full";
pub const QUEUE_FULL_LOG: &str = "send_image_queue_full_message_failed";

pub type UrlDownload = Result<ImageDownloadResult, DownloadError<ContentTypeError>>;

pub trait Commands: Send + Sync + 'static {
    fn ask_image<P>(&self, ask: Ask<'_>, prepare: P) -> impl Future<Output = ()> + Send
    where
        P: Future<Output = ImagePreparation> + Send;

    fn draw(
        &self,
        processing: &Processing,
        context: &MessageContext,
        command: chatbot_draw::Command,
    ) -> impl Future<Output = ()> + Send;

    fn has_previous_draw(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Result<bool, chatbot_draw::StateError>> + Send;
}

pub trait Runtime:
    GuardReporter + QueueNotifier + PolicyReplier + JobRuntime + Locker + Send + Sync + 'static
{
    type Commands: Commands;

    fn resolve_session(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Option<MessageContext>> + Send;

    fn download_image(
        &self,
        url: &str,
        limit: DownloadLimit,
    ) -> impl Future<Output = UrlDownload> + Send;

    fn settle_command(
        &self,
        context: &MessageContext,
        kind: &'static str,
        outcome: JobOutcome,
    ) -> impl Future<Output = Outcome> + Send;
}

pub struct Parts<F> {
    pub observed: Arc<StateStore>,
    pub assembler: Arc<Assembler<F>>,
    pub guard: BlockingGuard,
    pub messages: Arc<Catalog>,
    pub metrics: Arc<Metrics>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub job_timeout: Duration,
    pub max_queue_age: Duration,
    pub lock_timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SetupError {
    #[error("image {0} must be positive")]
    Timeout(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub key: &'static str,
    pub failure_log: &'static str,
}

impl Notice {
    const fn new(key: &'static str, failure_log: &'static str) -> Self {
        Self { key, failure_log }
    }

    const fn policy(self) -> ReplyPolicy {
        ReplyPolicy {
            request_phase: "",
            failure_log: self.failure_log,
            on_success: None,
            on_failure: None,
        }
    }
}

pub const USAGE: Notice = Notice::new("bot.image.usage", "send_image_usage_message_failed");
pub const DOWNLOAD_FAILED: Notice = Notice::new(
    "bot.image.download_failed",
    "send_image_download_failure_message_failed",
);
pub const MULTIPLE_REFERENCES: Notice = Notice::new(
    "bot.draw.multiple_references_unsupported",
    "send_draw_multiple_references_unsupported_failed",
);
pub const IMAGE_REFERENCE_UNAVAILABLE: Notice = Notice::new(
    "bot.image.reference_unavailable",
    "send_image_reference_unavailable_message_failed",
);
pub const DRAW_REFERENCE_UNAVAILABLE: Notice = Notice::new(
    "bot.draw.reference_unavailable",
    "send_draw_reference_unavailable_message_failed",
);
pub const FILE_ANALYSIS_UNSUPPORTED_KEY: &str = "bot.image.file_analysis_unsupported";

pub struct Controller<R: Runtime, F = iris_client::Client> {
    commands: Arc<R::Commands>,
    parts: Parts<F>,
    settings: Settings,
    runtime: R,
}

impl<R: Runtime, F: ChunkFetcher + Send + Sync + 'static> Controller<R, F> {
    pub fn new(
        parts: Parts<F>,
        settings: Settings,
        runtime: R,
        commands: Arc<R::Commands>,
    ) -> Result<Self, SetupError> {
        for (name, value) in [
            ("job timeout", settings.job_timeout),
            ("queue age", settings.max_queue_age),
            ("lock timeout", settings.lock_timeout),
        ] {
            if value.is_zero() {
                return Err(SetupError::Timeout(name));
            }
        }
        Ok(Self {
            commands,
            parts,
            settings,
            runtime,
        })
    }

    pub const fn runtime(&self) -> &R {
        &self.runtime
    }

    pub async fn ask_without_image(&self, context: &MessageContext) {
        if context.user_id.trim().is_empty() {
            self.parts.metrics.count(Event::BotIgnored);
            return;
        }
        self.say(context, USAGE).await;
    }

    pub async fn tip(&self, context: &MessageContext) {
        self.say(context, USAGE).await;
    }

    async fn say(&self, context: &MessageContext, notice: Notice) -> bool {
        let message = self
            .parts
            .messages
            .get_in(&context.room_id, notice.key, &[]);
        self.runtime
            .send_reply_with_policy(context, &message, notice.policy())
            .await
    }

    async fn say_to_user(&self, context: &MessageContext, notice: Notice) {
        if context.user_id.trim().is_empty() {
            self.parts.metrics.count(Event::BotIgnored);
        } else {
            self.say(context, notice).await;
        }
    }
}
