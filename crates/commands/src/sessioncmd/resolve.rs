use chatbot_features::types::MessageContext;
use chatbot_session::{SessionError, SessionMetadata, ThreadResolution, ThreadResolutionSource};

use super::{Controller, Error, Runtime, owner};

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

    pub async fn thread_session_linked(&self, context: &MessageContext) -> Result<bool, Error> {
        let Some(thread_id) = context.session_thread_key() else {
            return Ok(false);
        };
        let resolved = self
            .stores
            .metadata
            .resolve_thread(owner(context), thread_id)
            .await;
        match resolved {
            Ok(_) => Ok(true),
            Err(SessionError::MetadataNotFound) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn resolve(&self, context: &mut MessageContext) -> Result<(), Error> {
        let Some(thread_id) = context.session_thread_key().map(str::to_owned) else {
            return self.resolve_root(context).await;
        };
        self.resolve_thread(context, &thread_id).await
    }

    async fn resolve_thread(
        &self,
        context: &mut MessageContext,
        thread_id: &str,
    ) -> Result<(), Error> {
        let resolved = self
            .stores
            .metadata
            .resolve_thread(owner(context), thread_id)
            .await;
        let resolution = match resolved {
            Err(SessionError::MetadataNotFound) => return Ok(()),
            resolved => resolved?,
        };
        let exact = resolution.source == ThreadResolutionSource::ExactMetadata;
        if exact && resolution.metadata.thread_id.trim() != thread_id {
            return Err(Error::ExactThreadMismatch);
        }
        self.adopt_thread(context, resolution).await
    }

    async fn adopt_thread(
        &self,
        context: &mut MessageContext,
        ThreadResolution { metadata, source }: ThreadResolution,
    ) -> Result<(), Error> {
        if !owned_by(&metadata, context) {
            return Err(Error::ScopeMismatch);
        }
        self.stores
            .replies
            .check_session_reply_allowed(&metadata.session_id)
            .await?;
        adopt(context, metadata);
        tracing::info!(source = source.into_str(), "session_thread_resolved");
        Ok(())
    }

    async fn resolve_root(&self, context: &mut MessageContext) -> Result<(), Error> {
        let active = self
            .stores
            .catalog
            .get_active_session(owner(context))
            .await?;
        let Some(session_id) = active.filter(|session_id| !session_id.is_empty()) else {
            return Ok(());
        };
        let rows = self
            .stores
            .metadata
            .get_by_session_ids(std::slice::from_ref(&session_id))
            .await?;
        let metadata = match <[SessionMetadata; 1]>::try_from(rows) {
            Ok([metadata]) => metadata,
            Err(rows) if rows.is_empty() => return Ok(()),
            Err(_) => return Err(Error::ScopeMismatch),
        };
        if metadata.session_id != session_id || !owned_by(&metadata, context) {
            return Err(Error::ScopeMismatch);
        }
        self.stores
            .replies
            .check_session_reply_allowed(&session_id)
            .await?;
        adopt(context, metadata);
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
