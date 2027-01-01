use std::sync::Arc;

use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_quota::usage;
use chatbot_session::{Catalog, MetadataRepo, messages};
use chatbot_state::storage::statedb::StateDb;

use super::runtime::Runtime;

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
    pub(super) pending: Arc<chatbot_session::planning::Pending>,
    pub(super) stores: Stores,
    pub(super) messages: Arc<messages::Catalog>,
    pub(super) limits: Limits,
    pub(super) runtime: R,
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

    pub(super) async fn reply(
        &self,
        context: &MessageContext,
        message: &str,
        failure_log: &'static str,
    ) {
        let policy = ReplyPolicy::new(failure_log);
        self.runtime
            .send_reply_with_policy(context, message, policy)
            .await;
    }

    pub(super) async fn reply_key(
        &self,
        context: &MessageContext,
        key: &str,
        failure_log: &'static str,
    ) {
        let message = self.messages.get_in(&context.room_id, key, &[]);
        self.reply(context, &message, failure_log).await;
    }
}
