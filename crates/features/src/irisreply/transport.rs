use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use iris_client::{
    Client, HttpError, ReplyConflict, ReplyMeta, ReplyPayload, ReplyReceipt, ReplyStatusSnapshot,
};

pub trait ReplyTransport: Sync {
    fn send(
        &self,
        room: &str,
        payload: ReplyPayload<'_>,
        meta: &ReplyMeta,
    ) -> impl Future<Output = Result<ReplyReceipt, TransportError>> + Send;

    fn reply_status(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<ReplyStatusSnapshot, TransportError>> + Send;
}

impl ReplyTransport for Client {
    async fn send(
        &self,
        room: &str,
        payload: ReplyPayload<'_>,
        meta: &ReplyMeta,
    ) -> Result<ReplyReceipt, TransportError> {
        self.send_reply(room, payload, meta)
            .await
            .map_err(TransportError::from)
    }

    async fn reply_status(&self, request_id: &str) -> Result<ReplyStatusSnapshot, TransportError> {
        self.get_reply_status(request_id)
            .await
            .map_err(TransportError::from)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FailureClass {
    pub retryable: bool,
    pub permanent: bool,
    pub conflict: Option<ReplyConflict>,
    pub retry_after: Duration,
}

#[derive(Clone, Debug)]
enum TransportCause {
    HandoffDenied,
    Message(String),
    Client(Arc<iris_client::Error>),
}

#[derive(Clone, Debug)]
pub struct TransportError {
    class: FailureClass,
    cause: TransportCause,
}

impl TransportError {
    pub(super) fn handoff_denied() -> Self {
        Self {
            class: FailureClass::default(),
            cause: TransportCause::HandoffDenied,
        }
    }

    pub(super) const fn is_handoff_denied(&self) -> bool {
        matches!(self.cause, TransportCause::HandoffDenied)
    }

    pub fn new(class: FailureClass, message: impl Into<String>) -> Self {
        Self {
            class,
            cause: TransportCause::Message(message.into()),
        }
    }

    pub const fn class(&self) -> FailureClass {
        self.class
    }

    pub const fn is_retryable(&self) -> bool {
        self.class.retryable
    }

    pub const fn is_permanent(&self) -> bool {
        self.class.permanent
    }

    pub const fn conflict(&self) -> Option<ReplyConflict> {
        self.class.conflict
    }

    pub fn is_not_sent(&self) -> bool {
        match &self.cause {
            TransportCause::HandoffDenied => true,
            TransportCause::Client(error) => error.is_not_sent(),
            TransportCause::Message(_) => false,
        }
    }

    pub(super) fn is_rate_limited(&self) -> bool {
        matches!(&self.cause, TransportCause::Client(error) if error.is_rate_limited())
    }

    pub(super) fn is_not_admitted(&self) -> bool {
        self.is_not_sent() || self.is_rate_limited()
    }

    pub(super) fn is_reissuable(&self) -> bool {
        self.class
            .conflict
            .is_some_and(ReplyConflict::is_reissuable)
    }

    pub(super) fn invalid_receipt(&self) -> bool {
        matches!(&self.cause, TransportCause::Client(error) if error.is_invalid_reply_receipt())
    }
}

impl From<iris_client::Error> for TransportError {
    fn from(error: iris_client::Error) -> Self {
        let class = FailureClass {
            retryable: error.is_retryable(),
            permanent: error.is_permanent(),
            conflict: error.reply_conflict(),
            retry_after: error
                .http_error()
                .and_then(HttpError::retry_after)
                .unwrap_or_default(),
        };
        Self {
            class,
            cause: TransportCause::Client(Arc::new(error)),
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            TransportCause::HandoffDenied => {
                formatter.write_str("Iris handoff no longer permitted")
            }
            TransportCause::Message(message) => formatter.write_str(message),
            TransportCause::Client(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.cause {
            TransportCause::HandoffDenied | TransportCause::Message(_) => None,
            TransportCause::Client(error) => error.source(),
        }
    }
}
