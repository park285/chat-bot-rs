mod admit;
mod job;
mod request;
mod settle;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chatbot_guard::promptguard::BlockingGuard;
use chatbot_media::ImageSource;
use chatbot_observability::Metrics;
use chatbot_quota::{DrawOperation, Enforcer};
use chatbot_session::Session;
use chatbot_session::messages::Catalog;
use chatbot_session::prompt::{PromptError, Store};
use thiserror::Error;

pub use request::{Base, Command};

use super::creator::Creator;
use super::state::{StateError, StateStore, has_reusable_scope};
use chatbot_features::types::{
    GuardReporter, HandoffGuard, ImageDownloadResult, JobRuntime, Locker, MessageContext,
    PolicyReplier, QueueNotifier, ReplyPolicy, ReplySender,
};

use super::DEPENDENCY_TIMEOUT;
const SYSTEM_KEY: &str = "image_generation.system";
const REFRESH_KEY: &str = "image_generation.edit_refresh_user";

pub struct DrawTurn {
    pub context: MessageContext,
    pub operation: DrawOperation,
    pub prompt: String,
    pub answer: String,
}

pub trait Runtime:
    GuardReporter
    + QueueNotifier
    + PolicyReplier
    + JobRuntime
    + Locker
    + ReplySender<Error: std::error::Error + 'static>
    + Send
    + Sync
    + 'static
{
    type LoadError: std::error::Error + Send + 'static;
    type SessionError: std::error::Error + Send + Sync + 'static;

    fn resolve_session(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Option<MessageContext>> + Send;

    fn session(
        &self,
        session_id: &str,
    ) -> impl Future<Output = Result<Option<Session>, Self::SessionError>> + Send;

    fn load_image(
        &self,
        context: &MessageContext,
        source: &ImageSource,
    ) -> impl Future<Output = Result<ImageDownloadResult, Self::LoadError>> + Send;

    fn send_mention(&self, context: &MessageContext) -> impl Future<Output = ()> + Send;

    fn send_guarded_mention(
        &self,
        context: &MessageContext,
        guard: &dyn HandoffGuard,
    ) -> impl Future<Output = ()> + Send {
        async move {
            if guard.permits().await {
                self.send_mention(context).await;
            }
        }
    }

    fn finalize_draw(&self, turn: DrawTurn) -> impl Future<Output = bool> + Send;
}

pub struct Parts {
    pub creator: Arc<Creator>,
    pub states: StateStore,
    pub quota: Arc<Enforcer>,
    pub prompts: Arc<Store>,
    pub guard: BlockingGuard,
    pub messages: Arc<Catalog>,
    pub metrics: Arc<Metrics>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub job_timeout: Duration,
    pub max_queue_age: Duration,
    pub quota_lease: Duration,
    pub ask_lock_timeout: Duration,
    pub image_lock_timeout: Duration,
    pub primary_timeout: Duration,
    pub cleanup_reserve: Duration,
    pub exempt_rooms: HashSet<String>,
    pub exempt_users: HashSet<String>,
}

#[derive(Debug, Error)]
pub enum SetupError {
    #[error("draw prompt setup")]
    Prompt(#[source] PromptError),
    #[error("draw {0} must be positive")]
    Timeout(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Notice {
    key: &'static str,
    failure_log: &'static str,
    phase: &'static str,
}

impl Notice {
    const fn new(key: &'static str, failure_log: &'static str) -> Self {
        Self {
            key,
            failure_log,
            phase: "",
        }
    }

    const fn policy(self) -> ReplyPolicy {
        ReplyPolicy {
            request_phase: self.phase,
            failure_log: self.failure_log,
            on_success: None,
            on_failure: None,
        }
    }
}

const FAILED: Notice = Notice::new("bot.draw.failed", "send_draw_failure_message_failed");
const USAGE: Notice = Notice::new("bot.draw.usage", "send_draw_usage_message_failed");

pub struct Controller<R> {
    parts: Parts,
    system: String,
    settings: Settings,
    runtime: R,
}

impl<R: Runtime> Controller<R> {
    pub fn new(parts: Parts, settings: Settings, runtime: R) -> Result<Self, SetupError> {
        let system = parts
            .prompts
            .instruction(SYSTEM_KEY)
            .map_err(SetupError::Prompt)?;
        parts
            .prompts
            .require_variables(REFRESH_KEY, &["previous", "latest"])
            .map_err(SetupError::Prompt)?;
        for (name, value) in [
            ("job timeout", settings.job_timeout),
            ("queue age", settings.max_queue_age),
            ("quota lease", settings.quota_lease),
        ] {
            if value.is_zero() {
                return Err(SetupError::Timeout(name));
            }
        }
        Ok(Self {
            parts,
            system: system.trim().to_owned(),
            settings,
            runtime,
        })
    }

    pub async fn usage(&self, context: &MessageContext) {
        self.say(context, USAGE).await;
    }

    pub async fn has_previous_state(&self, context: &MessageContext) -> Result<bool, StateError> {
        if !has_reusable_scope(context) {
            return Ok(false);
        }
        match self.parts.states.get(context).await {
            Ok(state) => Ok(state.is_some()),
            Err(StateError::NoValidCandidate(_)) => Ok(false),
            Err(error) => Err(error),
        }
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
}
