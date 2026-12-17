use std::future::Future;
use std::sync::Arc;

use chatbot_features::types::{JobRuntime, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_state::inbox::Outcome;
use chatbot_state::messages::Catalog;

use super::analytics::Analytics;
use super::chat_id;
use super::failure::Failure;
use super::summary::Summarizer;
use super::volume::{member_stats_request, render_volume};

pub trait Runtime: PolicyReplier + JobRuntime {
    fn begin_summary(
        &self,
        meta: &MessageContext,
        deadline: tokio::time::Instant,
    ) -> impl Future<Output = bool> + Send;

    fn send_summary(
        &self,
        meta: &MessageContext,
        reply: &str,
        policy: ReplyPolicy,
    ) -> impl Future<Output = Outcome> + Send;

    fn chat_analytics_failed(
        &self,
        meta: &MessageContext,
        failure: &Failure,
    ) -> impl Future<Output = ()> + Send;
}

pub struct Sources<A, L> {
    pub analytics: A,
    pub history: Option<L>,
}

pub struct Controller<R, A, L> {
    pub(super) runtime: R,
    pub(super) sources: Sources<A, L>,
    pub(super) catalog: Arc<Catalog>,
    pub(super) summarizer: Summarizer,
}

pub(super) const fn policy(failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy {
        request_phase: "",
        failure_log,
        on_success: None,
        on_failure: None,
    }
}

impl<R: Runtime, A: Analytics, L: Sync> Controller<R, A, L> {
    pub const fn new(
        runtime: R,
        sources: Sources<A, L>,
        catalog: Arc<Catalog>,
        summarizer: Summarizer,
    ) -> Self {
        Self {
            runtime,
            sources,
            catalog,
            summarizer,
        }
    }

    pub(super) async fn reply(
        &self,
        meta: &MessageContext,
        text: &str,
        failure_log: &'static str,
    ) -> bool {
        self.runtime
            .send_reply_with_policy(meta, text, policy(failure_log))
            .await
    }

    pub(super) async fn fail(&self, meta: &MessageContext, failure: Failure) {
        if matches!(&failure, Failure::Summary(super::failure::SummaryError::Generation(source)) if source.rejected())
        {
            chatbot_features::types::Finalization::commit(meta.record_generation_rejection()).await;
        }
        self.runtime.chat_analytics_failed(meta, &failure).await;
    }

    pub async fn handle_chat_volume(&self, meta: &MessageContext) {
        let Some(room) = chat_id(&meta.room_id) else {
            return self.fail(meta, Failure::InvalidRoomId).await;
        };
        match self
            .sources
            .analytics
            .member_stats(&member_stats_request(room))
            .await
        {
            Ok(stats) => {
                self.reply(
                    meta,
                    &render_volume(&stats),
                    "send_chat_volume_reply_failed",
                )
                .await;
            }
            Err(error) => self.fail(meta, Failure::Volume(Box::new(error))).await,
        }
    }
}
