mod delivery;
mod failure;
mod identity;
mod policy;
mod reply;
mod sender;
#[cfg(test)]
mod tests;
mod transport;

use iris_client::ReplyAcceptedResponse;

pub use failure::{DeliveryError, ReplyKind};
pub use identity::{
    answer_client_request_id, artifact_client_request_id, batch_client_request_id,
    client_request_id, client_request_id_for_canonical, content_reply_identity,
    draw_image_client_request_id, image_client_request_id, image_reply_command, truncated_hash,
    truncated_log_hash,
};
pub use policy::{InvalidPollPolicy, PollPolicy, RetryPolicy};
pub use reply::{MAX_MARKDOWN_BYTES, MarkdownTooLarge, TextReply};
pub use sender::Sender;
pub use transport::{ConflictCode, FailureClass, ReplyTransport, TransportError};

tokio::task_local! {
    pub(super) static QUESTION_REPLY: ();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeliveryOutcome {
    Fresh,
    Duplicate,
    Conflict,
}

impl DeliveryOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Duplicate => "duplicate",
            Self::Conflict => "conflict",
        }
    }

    pub const fn is_confirmed(self) -> bool {
        matches!(self, Self::Fresh | Self::Duplicate)
    }

    fn of(accepted: &ReplyAcceptedResponse) -> Self {
        if accepted.duplicate == Some(true) {
            Self::Duplicate
        } else {
            Self::Fresh
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Confirmed {
    Fresh,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unconfirmed {
    Conflict,
    NotSent,
    Permanent,
    Unknown,
}

pub type Delivery = Result<Confirmed, Unconfirmed>;

impl Confirmed {
    pub(crate) const fn of(outcome: DeliveryOutcome) -> Option<Self> {
        match outcome {
            DeliveryOutcome::Fresh => Some(Self::Fresh),
            DeliveryOutcome::Duplicate => Some(Self::Duplicate),
            DeliveryOutcome::Conflict => None,
        }
    }

    pub(crate) const fn either_fresh(self, other: Self) -> Self {
        match (self, other) {
            (Self::Duplicate, Self::Duplicate) => Self::Duplicate,
            _ => Self::Fresh,
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Duplicate => "duplicate",
        }
    }
}
