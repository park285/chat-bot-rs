use std::future::Future;
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_platform::digest::hex;
use chatbot_valkey::ttlwindow::{self, ValkeyStore};
use tokio::time::{Instant, timeout_at};
use tokio_util::task::TaskTracker;
use tokio_util::task::task_tracker::TaskTrackerToken;

use super::lane::CloseError;
use super::reply::Replies;

pub const SUPPRESS_WINDOW: Duration = Duration::from_mins(1);
pub const RELEASE_TIMEOUT: Duration = Duration::from_secs(1);
const NOTICE_PHASE: &str = "queue-full";

pub trait Windows: Sync {
    type Error: std::error::Error + Send + 'static;

    fn reserve(
        &self,
        key: &str,
        token: &str,
        ttl: Duration,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    fn release(
        &self,
        key: &str,
        token: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

impl Windows for ValkeyStore {
    type Error = ttlwindow::Error;

    async fn reserve(
        &self,
        key: &str,
        token: &str,
        ttl: Duration,
    ) -> Result<bool, ttlwindow::Error> {
        Self::reserve(self, key, token, ttl).await
    }

    async fn release(&self, key: &str, token: &str) -> Result<(), ttlwindow::Error> {
        Self::release(self, key, token).await
    }
}

pub fn queue_full_notice_key(room_id: &str, message_key: &str) -> String {
    format!("chatbot:queue-full-notice:{{{room_id}}}:{message_key}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub message_key: &'static str,
    pub failure_log: &'static str,
}

pub struct QueueFullNotices<W> {
    windows: W,
    active: TaskTracker,
}

impl<W: Windows + Clone + Send + 'static> QueueFullNotices<W> {
    pub fn new(windows: W) -> Self {
        Self {
            windows,
            active: TaskTracker::new(),
        }
    }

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
        let active = self.active.token();
        if self.active.is_closed() {
            return;
        }
        let reservation = Reservation {
            _active: active,
            windows: self.windows.clone(),
            key: queue_full_notice_key(&meta.room_id, message_key),
            token: notice_token(),
            room: meta.room_id.clone(),
            message_key,
        };
        let held = match tokio::spawn(reservation.acquire()).await {
            Ok(Some(held)) => held,
            Ok(None) => return,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => {
                warn(
                    "queue_full_notice_reservation_cancelled",
                    &meta.room_id,
                    message_key,
                    &error,
                );
                return;
            }
        };
        let policy = ReplyPolicy {
            request_phase: NOTICE_PHASE,
            ..ReplyPolicy::new(failure_log)
        };
        if replies
            .send_message_with_policy(meta, message_key, policy)
            .await
        {
            held.keep();
            return;
        }
        held.release().await;
    }
}

struct Reservation<W> {
    _active: TaskTrackerToken,
    windows: W,
    key: String,
    token: String,
    room: String,
    message_key: &'static str,
}

impl<W: Windows + Clone + Send + 'static> Reservation<W> {
    async fn acquire(self) -> Option<Held<W>> {
        match self
            .windows
            .reserve(&self.key, &self.token, SUPPRESS_WINDOW)
            .await
        {
            Ok(false) => return None,
            Ok(true) => {}
            Err(error) => warn(
                "queue_full_notice_gate_failed",
                &self.room,
                self.message_key,
                &error,
            ),
        }
        Some(Held(Some(self)))
    }

    async fn release(&self) {
        let released = self.windows.release(&self.key, &self.token);
        match tokio::time::timeout(RELEASE_TIMEOUT, released).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.failed(&error),
            Err(elapsed) => self.failed(&elapsed),
        }
    }

    fn failed(&self, error: &(dyn std::error::Error + 'static)) {
        warn(
            "queue_full_notice_release_failed",
            &self.room,
            self.message_key,
            error,
        );
    }
}

struct Held<W: Windows + Clone + Send + 'static>(Option<Reservation<W>>);

impl<W: Windows + Clone + Send + 'static> Held<W> {
    fn keep(mut self) {
        self.0 = None;
    }

    async fn release(mut self) {
        if let Some(reservation) = &self.0 {
            reservation.release().await;
        }
        self.0 = None;
    }
}

impl<W: Windows + Clone + Send + 'static> Drop for Held<W> {
    fn drop(&mut self) {
        let Some(reservation) = self.0.take() else {
            return;
        };
        let runtime = match tokio::runtime::Handle::try_current() {
            Ok(runtime) => runtime,
            Err(error) => {
                reservation.failed(&error);
                return;
            }
        };
        runtime.spawn(async move {
            reservation.release().await;
        });
    }
}

fn notice_token() -> String {
    let mut bytes = [0_u8; 16];
    if SystemRandom::new().fill(&mut bytes).is_err() {
        tracing::warn!("queue_full_notice_token_unavailable");
    }
    hex(&bytes)
}

fn warn(event: &str, room: &str, message_key: &str, error: &(dyn std::error::Error + 'static)) {
    tracing::warn!(room, message_key, error = error, "{event}");
}
