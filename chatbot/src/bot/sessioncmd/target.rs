use crate::admin::audit::{AuditLog, Event};
use sqlitedb::WriteOptions;

use super::resolve::Mode;
use super::{COMMAND_LOCK_TIMEOUT, Controller, Error, Runtime};
use crate::bot::types::{LockScope, MessageContext};
use crate::session::reset_session_memory;

fn session_target(context: &MessageContext) -> Result<MessageContext, Error> {
    let room_id = context.room_id.trim();
    if room_id.is_empty() {
        return Err(Error::TargetRoomRequired);
    }
    let user_id = context.user_id.trim();
    if user_id.is_empty() {
        return Err(Error::TargetUserRequired);
    }
    Ok(MessageContext {
        room_id: room_id.to_owned(),
        user_id: user_id.to_owned(),
        active_session_id: String::new(),
        session_origin_thread_id: None,
        ..context.clone()
    })
}

impl<R: Runtime> Controller<R> {
    pub async fn snapshot_target(&self, context: &MessageContext) -> Result<MessageContext, Error> {
        let mut target = session_target(context)?;
        self.resolve(&mut target, Mode::Inspect).await?;
        Ok(target)
    }

    pub async fn reset_target(
        &self,
        context: &MessageContext,
        audit: Option<(AuditLog, Event)>,
    ) -> Result<(), Error> {
        let mut target = session_target(context)?;
        let _owner = self.target_lock(&target, LockScope::Session).await?;
        self.resolve(&mut target, Mode::Inspect).await?;
        let _locks = if target.active_session_id.is_empty() {
            None
        } else {
            Some((
                self.target_lock(&target, LockScope::Ask).await?,
                self.target_lock(&target, LockScope::Draw).await?,
                self.target_lock(&target, LockScope::Image).await?,
            ))
        };
        self.reset_session(&target, audit).await
    }

    pub async fn reset(&self, context: &MessageContext) {
        match self.reset_target(context, None).await {
            Ok(()) => {
                let done = "bot.reset.done";
                self.reply_key(context, done, "send_session_reset_message_failed")
                    .await;
            }
            Err(error) => {
                tracing::warn!(room = %context.room_id, error = &error as &(dyn std::error::Error + 'static), "session_reset_failed");
                let failed = "bot.errors.session_reset_failed";
                let failure_log = "send_session_reset_failure_message_failed";
                self.reply_key(context, failed, failure_log).await;
            }
        }
    }

    async fn target_lock(
        &self,
        target: &MessageContext,
        scope: LockScope,
    ) -> Result<R::Guard, Error> {
        self.runtime
            .acquire_lock(target, scope, COMMAND_LOCK_TIMEOUT)
            .await
            .ok_or(Error::TargetBusy(scope))
    }

    async fn reset_session(
        &self,
        target: &MessageContext,
        audit: Option<(AuditLog, Event)>,
    ) -> Result<(), Error> {
        let session_id = target.active_session_id.clone();
        self.stores
            .db
            .write(WriteOptions::default(), move |tx| {
                if !session_id.is_empty() {
                    reset_session_memory(tx, &session_id).map_err(Error::Session)?;
                }
                if let Some((audit, event)) = audit {
                    audit.append_in_transaction(tx, event)?;
                }
                Ok(())
            })
            .await
            .map_err(Error::from_write)
    }
}
