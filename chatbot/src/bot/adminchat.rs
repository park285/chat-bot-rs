mod failure;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;

use crate::admin::audit::{self, ListOptions};
use crate::admin::{
    AuditTrail, Authorizer, Denial, Paging, Principal, Role, RuntimeSummary, SessionTargets, Since,
    StatusSource, Target, render_session_chat, render_status_chat,
};
use crate::bot::parse::{AdminAction, AdminCommand};
use crate::bot::types::{MessageContext, PolicyReplier, ReplyPolicy, RoomId, ThreadId, UserId};
use crate::messages::Catalog;
use crate::platform::digest::log_ref;
use failure::Failure;

const DEFAULT_LIMIT: usize = 10;
const MAX_LIMIT: usize = 50;

pub trait Runtime: PolicyReplier + SessionTargets + StatusSource + AuditTrail {}

impl<T> Runtime for T where T: PolicyReplier + SessionTargets + StatusSource + AuditTrail {}

pub struct Chat {
    rooms: HashSet<String>,
    authorizer: Arc<Authorizer>,
    runtime: RuntimeSummary,
}

impl Chat {
    pub fn new(
        room_ids: &[String],
        authorizer: Option<Arc<Authorizer>>,
        runtime: RuntimeSummary,
    ) -> Option<Self> {
        let rooms: HashSet<String> = room_ids
            .iter()
            .map(|room| room.trim())
            .filter(|room| !room.is_empty())
            .map(str::to_owned)
            .collect();
        let authorizer = authorizer.filter(|_| !rooms.is_empty())?;
        Some(Self {
            rooms,
            authorizer,
            runtime,
        })
    }

    pub fn room_allowed(&self, room_id: &str) -> bool {
        self.rooms.contains(room_id.trim())
    }

    pub fn authorize_user(&self, user_id: &str, minimum: Role) -> Result<Principal, Denial> {
        self.authorizer.authorize_user(user_id, minimum)
    }
}

pub struct Controller<R> {
    chat: Option<Chat>,
    messages: Arc<Catalog>,
    runtime: R,
}

impl<R: Runtime> Controller<R> {
    pub const fn new(chat: Option<Chat>, messages: Arc<Catalog>, runtime: R) -> Self {
        Self {
            chat,
            messages,
            runtime,
        }
    }

    pub async fn handle(&self, context: &MessageContext, command: &AdminCommand<'_>) {
        let Some(chat) = &self.chat else {
            return;
        };
        if !chat.room_allowed(&context.room_id) {
            return;
        }
        let Ok(principal) = chat.authorize_user(&context.user_id, Role::Viewer) else {
            return;
        };
        let (message, failure_log) = match self.execute(chat, &principal, command).await {
            Ok(message) => (message, "send_admin_message_failed"),
            Err(failure) => {
                tracing::warn!(
                    error = %failure.detail(),
                    action = command.action.as_str(),
                    room = %context.room_id,
                    user_id = %log_ref(&context.user_id),
                    "admin_chat_command_failed"
                );
                let reply = failure.reply(command.action, &self.messages);
                (reply, "send_admin_failure_message_failed")
            }
        };
        let policy = ReplyPolicy::new(failure_log);
        self.runtime
            .send_reply_with_policy(context, &message, policy)
            .await;
    }

    async fn execute(
        &self,
        chat: &Chat,
        principal: &Principal,
        command: &AdminCommand<'_>,
    ) -> Result<String, Failure> {
        match command.action {
            AdminAction::Usage => Ok(failure::usage(&self.messages)),
            AdminAction::Status => {
                let snapshot = self.runtime.dependency_status().await;
                Ok(render_status_chat(principal, &snapshot, &chat.runtime))
            }
            AdminAction::Audit => self.audit(command).await,
            AdminAction::Session => self.session(command).await,
            AdminAction::SessionReset => self.reset(principal, command).await,
        }
    }

    async fn audit(&self, command: &AdminCommand<'_>) -> Result<String, Failure> {
        let paging = paging(command)?;
        let cursor = option(command, "cursor");
        let options = ListOptions {
            limit: paging.limit,
            offset: paging.offset,
            since: paging.since.map(Since::system_time),
            cursor: (!cursor.is_empty()).then(|| cursor.to_owned()),
        };
        let page = self
            .runtime
            .list_audit(options)
            .await
            .map_err(Failure::AuditList)?;
        Ok(audit::render_chat(&page))
    }

    async fn session(&self, command: &AdminCommand<'_>) -> Result<String, Failure> {
        let Some(room_id) = RoomId::parse(lookup(command, "roomId", 0)) else {
            return Err(Failure::Invalid("roomId is required"));
        };
        let paging = paging(command)?;
        let Some(user_id) = UserId::parse(option(command, "userId")) else {
            return Err(Failure::UserRequired);
        };
        let target = Target {
            room_id,
            thread_id: ThreadId::parse(option(command, "threadId")),
            user_id,
        };
        let session = self
            .runtime
            .load_session_target(&target)
            .await
            .map_err(Failure::SessionLoad)?
            .unwrap_or_default();
        Ok(render_session_chat(&target, &session, &paging))
    }

    async fn reset(
        &self,
        principal: &Principal,
        command: &AdminCommand<'_>,
    ) -> Result<String, Failure> {
        if !principal.role.allows(Role::Operator) {
            return Err(Failure::Forbidden);
        }
        let Some(room_id) = RoomId::parse(lookup(command, "roomId", 0)) else {
            return Err(Failure::Invalid("roomId is required"));
        };
        let Some(user_id) = UserId::parse(lookup(command, "userId", 2)) else {
            return Err(Failure::UserRequired);
        };
        let target = Target {
            room_id,
            thread_id: ThreadId::parse(lookup(command, "threadId", 1)),
            user_id,
        };
        self.runtime
            .reset_session_target(&target)
            .await
            .map_err(Failure::SessionReset)?;
        self.record_reset(principal, &target).await;
        Ok(format!(
            "세션 리셋 완료: room={} thread={} user={}",
            target.room_id,
            target.thread_id_str(),
            target.user_id
        ))
    }

    async fn record_reset(&self, principal: &Principal, target: &Target) {
        let event = audit::Event {
            action: "session_reset".to_owned(),
            admin_user_id: principal.user_id.clone(),
            room_id: target.room_id.as_str().to_owned(),
            thread_id: target.thread_id_str().to_owned(),
            user_id: target.user_id.as_str().to_owned(),
        };
        if let Err(error) = self.runtime.append_audit(event).await {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                action = "session_reset",
                "admin_audit_append_failed"
            );
        }
    }
}

fn paging(command: &AdminCommand<'_>) -> Result<Paging, Failure> {
    Paging::parse(
        |key| command.options.get(key).copied(),
        DEFAULT_LIMIT,
        MAX_LIMIT,
    )
    .map_err(|invalid| Failure::Invalid(invalid.reason()))
}

fn option<'a>(command: &AdminCommand<'a>, key: &str) -> &'a str {
    command.options.get(key).map_or("", |value| value.trim())
}

fn lookup<'a>(command: &AdminCommand<'a>, key: &str, index: usize) -> &'a str {
    let named = option(command, key);
    if !named.is_empty() {
        return named;
    }
    command
        .positionals
        .get(index)
        .map_or("", |value| value.trim())
}
