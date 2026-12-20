mod commands;
mod delete;
mod error;
mod list;
mod planning;
mod publication;
mod resolve;
mod runtime;
mod target;
mod transaction;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_quota::usage;
use chatbot_session::messages;
use chatbot_session::{Catalog, MetadataRepo, SessionOwner};
use chatbot_state::storage::statedb::StateDb;

pub use error::Error;
pub use publication::submission;
pub use runtime::Runtime;
pub use transaction::{PruneLimits, PrunePlan, PrunePolicy, prune_sessions};

pub const COMMAND_LOCK_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_COUNT_KEY: &str = "bot.session.errors.max_count";

pub struct Stores {
    pub db: Arc<StateDb>,
    pub catalog: Arc<Catalog>,
    pub metadata: Arc<MetadataRepo>,
    pub replies: usage::Repository,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_count: usize,
    pub max_list: usize,
    pub max_pinned: usize,
}

pub struct Controller<R> {
    pending: Arc<chatbot_session::planning::Pending>,
    stores: Stores,
    messages: Arc<messages::Catalog>,
    limits: Limits,
    runtime: R,
}

impl<R: Runtime> Controller<R> {
    pub fn new(
        stores: Stores,
        messages: Arc<messages::Catalog>,
        limits: Limits,
        runtime: R,
    ) -> Self {
        Self {
            pending: Arc::default(),
            stores,
            messages,
            limits,
            runtime,
        }
    }

    async fn reply(&self, context: &MessageContext, message: &str, failure_log: &'static str) {
        let policy = ReplyPolicy::new(failure_log);
        self.runtime
            .send_reply_with_policy(context, message, policy)
            .await;
    }

    async fn reply_key(&self, context: &MessageContext, key: &str, failure_log: &'static str) {
        let message = self.messages.get_in(&context.room_id, key, &[]);
        self.reply(context, &message, failure_log).await;
    }
}

fn owner(context: &MessageContext) -> SessionOwner<'_> {
    SessionOwner::new(&context.room_id, &context.user_id)
}

fn with_session(context: &MessageContext, session_id: &str) -> MessageContext {
    MessageContext {
        active_session_id: session_id.to_owned(),
        ..context.clone()
    }
}
