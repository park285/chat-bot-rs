use std::time::Duration;

use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{MessageContext, ReplyPolicy};
use tokio::time::{Instant, timeout_at};
use tokio_util::task::TaskTracker;

use super::lane::CloseError;
use super::reply::Replies;
use super::windows::Windows;

pub const SUPPRESS_WINDOW: Duration = Duration::from_mins(1);
const NOTICE_PHASE: &str = "queue-full";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub message_key: &'static str,
    pub failure_log: &'static str,
}

#[derive(Default)]
pub struct QueueFullNotices {
    windows: Windows,
    active: TaskTracker,
}

impl QueueFullNotices {
    pub(crate) async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        self.active.close();
        timeout_at(deadline, self.active.wait())
            .await
            .map_err(|_| CloseError {
                lane: "queue-full notice",
            })
    }

    pub async fn notify<T: ReplyTransport>(
        &self,
        replies: &Replies<T>,
        meta: &MessageContext,
        notice: Notice,
    ) {
        let Notice {
            message_key,
            failure_log,
        } = notice;
        let _active = self.active.token();
        if self.active.is_closed() {
            return;
        }
        let Some(window) = self
            .windows
            .reserve(&meta.room_id, message_key, SUPPRESS_WINDOW)
        else {
            return;
        };
        let policy = ReplyPolicy {
            request_phase: NOTICE_PHASE,
            ..ReplyPolicy::new(failure_log)
        };
        if replies
            .send_message_with_policy(meta, message_key, policy)
            .await
        {
            window.keep();
        }
    }
}
