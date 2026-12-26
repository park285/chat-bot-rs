use chatbot_draw::Base;
use chatbot_features::types::MessageContext;
use chatbot_media::{ChunkFetcher, ImageSource};
use chatbot_platform::digest::log_ref;
use tokio::time::timeout;

use super::observed::ObservedError;
use super::route::{self, Action, Intent, Sources};
use super::{Commands, Controller, DEPENDENCY_TIMEOUT, DOWNLOAD_FAILED, Runtime};

enum Observed {
    Missing,
    Found(Sources),
    Failed,
}

const STORE_FAILED: &str = "observed_image_store_failed";
const LOOKUP_FAILED: &str = "observed_image_lookup_failed";

const fn expired() -> ObservedError {
    ObservedError::Unavailable(sqlitedb::Error::Deadline)
}

impl<R: Runtime, F: ChunkFetcher + Send + Sync + 'static> Controller<R, F> {
    pub async fn remember(
        &self,
        context: &MessageContext,
        sources: &[ImageSource],
    ) -> Result<(), ObservedError> {
        if sources.is_empty() {
            return Ok(());
        }
        let store = self.parts.observed.store_sources(context, sources);
        let stored = timeout(DEPENDENCY_TIMEOUT, store)
            .await
            .unwrap_or_else(|_| Err(expired()));
        match stored {
            Err(ObservedError::AnchorKey) | Ok(()) => stored,
            Err(error) => {
                observed_failure(STORE_FAILED, context, &error);
                Err(error)
            }
        }
    }

    pub(super) async fn observed(
        &self,
        context: &MessageContext,
        intent: Intent<'_>,
    ) -> Action<'static> {
        let sources = match self.observed_sources(context).await {
            Observed::Found(sources) => sources,
            Observed::Missing => return Action::Decline,
            Observed::Failed => return Action::Notify(DOWNLOAD_FAILED),
        };
        match intent {
            Intent::Question(_) => Action::Ask(sources),
            Intent::Draw(_) => self.observed_draw(context, sources).await,
        }
    }

    async fn observed_draw(&self, context: &MessageContext, sources: Sources) -> Action<'static> {
        let previous = timeout(DEPENDENCY_TIMEOUT, self.commands.has_previous_draw(context)).await;
        match previous {
            Ok(Ok(true)) => Action::Draw(Base::Previous),
            Ok(Ok(false)) => route::uploaded(sources),
            Ok(Err(error)) => draw_state_failed(&error),
            Err(elapsed) => draw_state_failed(&elapsed),
        }
    }

    async fn observed_sources(&self, context: &MessageContext) -> Observed {
        let lookup = self.parts.observed.get_sources(context);
        let loaded = timeout(DEPENDENCY_TIMEOUT, lookup)
            .await
            .unwrap_or_else(|_| Err(expired()));
        match loaded {
            Ok(None) | Err(ObservedError::AnchorKey) => Observed::Missing,
            Ok(Some(sources)) => {
                Sources::from_vec(sources).map_or(Observed::Failed, Observed::Found)
            }
            Err(error) => {
                observed_failure(LOOKUP_FAILED, context, &error);
                Observed::Failed
            }
        }
    }
}

fn draw_state_failed(error: &(dyn std::error::Error + 'static)) -> Action<'static> {
    tracing::warn!(error = error, "draw_state_lookup_failed");
    Action::Notify(DOWNLOAD_FAILED)
}

fn observed_failure(event: &str, context: &MessageContext, error: &ObservedError) {
    tracing::warn!(
        error = error as &(dyn std::error::Error + 'static),
        room_ref = %log_ref(&context.room_id),
        thread_id_ref = %log_ref(&context.thread_id),
        chat_log_id_ref = %log_ref(&context.chat_log_id),
        user_id_ref = %log_ref(&context.user_id),
        thread_from_chat_log_graft = context.thread_from_chat_log_graft,
        "{event}"
    );
}
