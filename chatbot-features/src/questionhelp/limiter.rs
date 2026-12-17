use std::time::Duration;

use chatbot_platform::ttlwindow::{self, ValkeyStore};
use thiserror::Error;

pub const DEFAULT_WINDOW: Duration = Duration::from_mins(1);

pub struct Limiter {
    windows: ValkeyStore,
    window: Duration,
}

impl Limiter {
    pub const fn new(windows: ValkeyStore, window: Duration) -> Self {
        Self {
            windows,
            window: if window.is_zero() {
                DEFAULT_WINDOW
            } else {
                window
            },
        }
    }

    pub async fn allow(&self, room_id: &str, user_id: &str) -> Result<bool, LimitError> {
        let key = format!(
            "chatbot:question-help-cards:{{{}}}:{}",
            room_id.trim(),
            user_id.trim()
        );
        self.windows
            .reserve(&key, "1", self.window)
            .await
            .map_err(LimitError)
    }
}

#[derive(Debug, Error)]
#[error("reserve question help card window: {0}")]
pub struct LimitError(#[source] ttlwindow::Error);
