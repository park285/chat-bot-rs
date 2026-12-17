use chatbot_features::types::MessageContext;
use chatbot_state::session::{
    SessionError, SessionMetadata, ThreadResolution, ThreadResolutionSource,
};

use super::{Controller, Error, Runtime, owner};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Publish,
    Inspect,
}

impl<R: Runtime> Controller<R> {
    pub async fn restore_reply_session(
        &self,
        context: &mut MessageContext,
        session_id: &str,
    ) -> Result<(), Error> {
        if session_id.trim().is_empty() {
            return Err(Error::ScopeMismatch);
        }
        let rows = self
            .stores
            .metadata
            .get_by_session_ids(&[session_id.to_owned()])
            .await?;
        let [metadata] =
            <[SessionMetadata; 1]>::try_from(rows).map_err(|_| Error::ScopeMismatch)?;
        if metadata.session_id != session_id || !owned_by(&metadata, context) {
            return Err(Error::ScopeMismatch);
        }
        self.stores
            .replies
            .check_session_reply_allowed(session_id)
            .await?;
        adopt(context, metadata);
        Ok(())
    }

    pub async fn resolve_active_session(&self, context: &mut MessageContext) -> Result<(), Error> {
        self.resolve(context, Mode::Publish).await
    }

    pub(super) async fn resolve(
        &self,
        context: &mut MessageContext,
        mode: Mode,
    ) -> Result<(), Error> {
        let Some(thread_id) = context.session_thread_key().map(str::to_owned) else {
            return self.resolve_root(context, mode).await;
        };
        self.resolve_thread(context, &thread_id, mode).await
    }

    async fn resolve_thread(
        &self,
        context: &mut MessageContext,
        thread_id: &str,
        mode: Mode,
    ) -> Result<(), Error> {
        let resolved = self
            .stores
            .metadata
            .resolve_thread(owner(context), thread_id)
            .await;
        let resolution = match resolved {
            Err(SessionError::MetadataNotFound) => {
                return self
                    .create_for_scope(context, thread_id.to_owned(), mode)
                    .await;
            }
            resolved => resolved?,
        };
        let exact = resolution.source == ThreadResolutionSource::ExactMetadata;
        if exact && resolution.metadata.thread_id.trim() != thread_id {
            return Err(Error::ExactThreadMismatch);
        }
        self.adopt_thread(context, resolution, mode).await?;
        Ok(())
    }

    async fn adopt_thread(
        &self,
        context: &mut MessageContext,
        ThreadResolution { metadata, source }: ThreadResolution,
        mode: Mode,
    ) -> Result<(), Error> {
        if !owned_by(&metadata, context) {
            return Err(Error::ScopeMismatch);
        }
        self.stores
            .replies
            .check_session_reply_allowed(&metadata.session_id)
            .await?;
        if mode == Mode::Publish {
            self.stores
                .catalog
                .set_active_session(owner(context), &metadata.session_id, None)
                .await?;
        }
        adopt(context, metadata);
        tracing::info!(source = source.as_str(), "session_thread_resolved");
        Ok(())
    }

    async fn resolve_root(&self, context: &mut MessageContext, mode: Mode) -> Result<(), Error> {
        let active = self
            .stores
            .catalog
            .get_active_session(owner(context))
            .await?;
        let Some(session_id) = active.filter(|session_id| !session_id.is_empty()) else {
            return self.create_for_scope(context, String::new(), mode).await;
        };
        let rows = self
            .stores
            .metadata
            .get_by_session_ids(std::slice::from_ref(&session_id))
            .await?;
        let metadata = match <[SessionMetadata; 1]>::try_from(rows) {
            Ok([metadata]) => metadata,
            Err(rows) if rows.is_empty() => {
                return self.create_for_scope(context, String::new(), mode).await;
            }
            Err(_) => return Err(Error::ScopeMismatch),
        };
        if metadata.session_id != session_id || !owned_by(&metadata, context) {
            return Err(Error::ScopeMismatch);
        }
        self.stores
            .replies
            .check_session_reply_allowed(&session_id)
            .await?;
        if mode == Mode::Publish {
            self.stores
                .catalog
                .set_active_session(owner(context), &session_id, None)
                .await?;
        }
        adopt(context, metadata);
        Ok(())
    }

    async fn create_for_scope(
        &self,
        context: &mut MessageContext,
        thread_id: String,
        mode: Mode,
    ) -> Result<(), Error> {
        if mode == Mode::Inspect {
            return Ok(());
        }
        self.create_session(context, thread_id).await?;
        tracing::info!(source = "new_session", "session_thread_resolved");
        Ok(())
    }
}

fn owned_by(metadata: &SessionMetadata, context: &MessageContext) -> bool {
    metadata.room_id == context.room_id && metadata.user_id == context.user_id
}

fn adopt(context: &mut MessageContext, metadata: SessionMetadata) {
    context.session_plan = None;
    context.active_session_id = metadata.session_id;
    context.session_origin_thread_id = MessageContext::trimmed_non_empty(&metadata.thread_id);
}
