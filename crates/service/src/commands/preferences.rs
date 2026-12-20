use std::time::Duration;

use chatbot_commands::question::{
    self, Dashboard, Layout, STATUS_UNAVAILABLE, StatusSnapshot, on_off,
};
use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::MessageContext;
use chatbot_inbox::Outcome;
use chatbot_quota::Enforcer;
use chatbot_state::storage::userprefs::{self, Store};
use thiserror::Error;
use tokio::time::{Instant, timeout_at};

use crate::reply::Replies;

#[derive(Debug, Error)]
pub enum PersonaSaveError {
    #[error(transparent)]
    Store(#[from] userprefs::Error),
    #[error("preference write deadline exceeded")]
    Timeout,
}

const IMAGE_DISABLED: &str = "비활성";
const IMAGE_EXEMPT: &str = "한도 제외";
const TOGGLE_FAILED_KEY: &str = "bot.thread.toggle_failed";

pub struct ImageQuota<'a> {
    pub enforcer: Option<&'a Enforcer>,
    pub exempt: bool,
}

pub struct Preferences {
    store: Store,
    lookup_timeout: Duration,
}

impl Preferences {
    pub const fn new(store: Store, lookup_timeout: Duration) -> Self {
        Self {
            store,
            lookup_timeout,
        }
    }

    pub async fn lookup(&self, meta: &MessageContext) -> Option<userprefs::Preferences> {
        self.lookup_by(
            Instant::now() + self.lookup_timeout,
            &meta.room_id,
            &meta.user_id,
        )
        .await
    }

    async fn lookup_by(
        &self,
        deadline: Instant,
        room_id: &str,
        user_id: &str,
    ) -> Option<userprefs::Preferences> {
        match timeout_at(deadline, self.store.preferences(user_id)).await {
            Ok(Ok(preferences)) => Some(preferences),
            Ok(Err(error)) => {
                tracing::warn!(
                    room = room_id,
                    error = &error as &(dyn std::error::Error + 'static),
                    "user_preference_lookup_failed"
                );
                None
            }
            Err(_) => {
                tracing::warn!(
                    room = room_id,
                    error = "lookup deadline exceeded",
                    "user_preference_lookup_failed"
                );
                None
            }
        }
    }

    pub async fn load(&self, meta: &mut MessageContext, thread_replies: bool, persona: bool) {
        if !thread_replies && !persona {
            return;
        }
        let Some(preferences) = self.lookup(meta).await else {
            return;
        };
        if thread_replies {
            meta.thread_replies = Some(preferences.thread_replies_enabled);
        }
        if persona {
            meta.persona_id = Some(preferences.persona_id);
        }
    }

    pub async fn set_persona(
        &self,
        meta: &MessageContext,
        persona_id: &str,
    ) -> Result<(), PersonaSaveError> {
        let written = tokio::time::timeout(
            self.lookup_timeout,
            self.store.set_persona_id(&meta.user_id, persona_id),
        )
        .await;
        match written {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(PersonaSaveError::Store(error)),
            Err(_) => Err(PersonaSaveError::Timeout),
        }
    }

    pub async fn toggle_thread_replies<T: ReplyTransport>(
        &self,
        replies: &Replies<T>,
        meta: &mut MessageContext,
        enabled: bool,
    ) -> Outcome {
        let written = tokio::time::timeout(
            self.lookup_timeout,
            self.store
                .set_thread_replies_enabled(&meta.user_id, enabled),
        )
        .await;
        if !matches!(written, Ok(Ok(()))) {
            replies
                .send_message(
                    meta,
                    TOGGLE_FAILED_KEY,
                    "send_thread_toggle_failure_message_failed",
                )
                .await;
            return Outcome::Success;
        }
        meta.thread_replies = Some(enabled);
        let key = if enabled {
            "bot.thread.enabled"
        } else {
            "bot.thread.disabled"
        };
        if replies
            .send_message(meta, key, "send_thread_toggle_confirmation_failed")
            .await
        {
            Outcome::Success
        } else {
            Outcome::Failed
        }
    }
}

pub struct StatusBoard<'a> {
    pub preferences: &'a Preferences,
    pub usage: &'a question::Replies,
    pub dashboard: Dashboard<'a>,
    pub quota: ImageQuota<'a>,
}

struct StatusTarget<'a> {
    room_id: &'a str,
    user_id: &'a str,
    sender_name: &'a str,
    thread_replies: &'a mut Option<bool>,
}

impl<'a> From<&'a mut MessageContext> for StatusTarget<'a> {
    fn from(meta: &'a mut MessageContext) -> Self {
        Self {
            room_id: &meta.room_id,
            user_id: &meta.user_id,
            sender_name: &meta.sender_name,
            thread_replies: &mut meta.thread_replies,
        }
    }
}

impl StatusBoard<'_> {
    pub async fn render(&self, meta: &mut MessageContext, include_help: bool) -> String {
        let target = StatusTarget::from(meta);
        let deadline = Instant::now() + self.preferences.lookup_timeout;
        let (preferences, image, usage) = tokio::join!(
            self.preferences
                .lookup_by(deadline, target.room_id, target.user_id),
            timeout_at(deadline, self.quota.status(target.user_id)),
            self.usage.usage_status(target.user_id, deadline),
        );
        let thread = preferences.map(|prefs| prefs.thread_replies_enabled);
        let snapshot = StatusSnapshot {
            thread: thread.map_or(STATUS_UNAVAILABLE, on_off).to_owned(),
            image: image.unwrap_or_else(|_| STATUS_UNAVAILABLE.to_owned()),
            usage,
        };
        let layout = if include_help {
            Layout::WithHelp
        } else {
            Layout::Compact
        };
        if thread.is_some() {
            *target.thread_replies = thread;
        }
        self.dashboard
            .for_room(target.room_id)
            .render(target.sender_name, layout, &snapshot)
    }
}

impl ImageQuota<'_> {
    async fn status(&self, user_id: &str) -> String {
        let Some(enforcer) = self.enforcer.filter(|enforcer| enforcer.limit() > 0) else {
            return IMAGE_DISABLED.to_owned();
        };
        if self.exempt {
            return IMAGE_EXEMPT.to_owned();
        }
        enforcer.snapshot(user_id).await.map_or_else(
            |_| STATUS_UNAVAILABLE.to_owned(),
            |snapshot| format!("{}/{}", snapshot.used, snapshot.limit),
        )
    }
}
