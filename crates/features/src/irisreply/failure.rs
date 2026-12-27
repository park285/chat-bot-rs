use std::fmt;

use chatbot_observability::answermetrics::DeliveryPhase;

use super::Unconfirmed;
use super::transport::TransportError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReplyKind {
    Message,
    Image,
    File,
}

impl ReplyKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Image => "image",
            Self::File => "file",
        }
    }
}

#[derive(Clone, Debug)]
pub enum DeliveryError {
    MissingClientRequestId,
    MixedImageBatch,
    Admission(TransportError),
    Conflict(TransportError),
    ReissueExhausted(TransportError),
    NotAccepted {
        kind: ReplyKind,
        delivery: String,
        request_id: String,
    },
    Failed {
        kind: ReplyKind,
        state: String,
        detail: String,
    },
    RoomNotJoined(ReplyKind),
    OutcomeUnknown {
        kind: ReplyKind,
        phase: DeliveryPhase,
        state: String,
        detail: String,
    },
    MissingRequestId {
        kind: ReplyKind,
        delivery: String,
    },
    Status(TransportError),
    StatusTimeout(ReplyKind),
}

impl DeliveryError {
    pub const fn phase(&self) -> DeliveryPhase {
        match self {
            Self::MissingClientRequestId | Self::MixedImageBatch => DeliveryPhase::OutputPrepare,
            Self::Admission(_)
            | Self::Conflict(_)
            | Self::ReissueExhausted(_)
            | Self::NotAccepted { .. } => DeliveryPhase::IrisAdmission,
            Self::Failed { .. }
            | Self::RoomNotJoined(_)
            | Self::MissingRequestId { .. }
            | Self::Status(_)
            | Self::StatusTimeout(_) => DeliveryPhase::IrisConfirmation,
            Self::OutcomeUnknown { phase, .. } => *phase,
        }
    }

    pub const fn failure_class(&self) -> &'static str {
        match self {
            Self::MissingClientRequestId => "missing_client_request_id",
            Self::MixedImageBatch => "mixed_image_batch",
            Self::Admission(_) => "admission",
            Self::Conflict(_) => "conflict",
            Self::ReissueExhausted(_) => "reissue_exhausted",
            Self::NotAccepted { .. } => "not_accepted",
            Self::Failed { .. } => "failed",
            Self::RoomNotJoined(_) => "room_not_joined",
            Self::OutcomeUnknown { .. } => "outcome_unknown",
            Self::MissingRequestId { .. } => "missing_request_id",
            Self::Status(_) => "status",
            Self::StatusTimeout(_) => "status_timeout",
        }
    }

    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Admission(error) => error.is_not_admitted() && error.is_retryable(),
            Self::Status(error) => error.is_retryable(),
            _ => false,
        }
    }

    pub const fn is_permanent(&self) -> bool {
        match self {
            Self::Admission(error) | Self::Status(error) | Self::Conflict(error) => {
                error.is_permanent()
            }
            Self::RoomNotJoined(_)
            | Self::MissingClientRequestId
            | Self::MixedImageBatch
            | Self::ReissueExhausted(_) => true,
            _ => false,
        }
    }

    pub const fn retry_after(&self) -> std::time::Duration {
        match self {
            Self::Admission(error) | Self::Status(error) => error.class().retry_after,
            _ => std::time::Duration::ZERO,
        }
    }
}

fn write_settled(
    formatter: &mut fmt::Formatter<'_>,
    kind: ReplyKind,
    verdict: &str,
    state: &str,
    detail: &str,
) -> fmt::Result {
    write!(
        formatter,
        "iris {} delivery {verdict}: state={state} detail={detail}",
        kind.as_str()
    )
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingClientRequestId => formatter.write_str(
                "iris reply clientRequestId is required; canonical message identity is missing",
            ),
            Self::MixedImageBatch => {
                formatter.write_str("iris image batch must target a single room and thread")
            }
            Self::Admission(_) => formatter.write_str("send iris reply"),
            Self::Conflict(_) => formatter.write_str("iris reply clientRequestId conflict"),
            Self::ReissueExhausted(_) => {
                formatter.write_str("send iris reply: pre-handoff retries exhausted")
            }
            Self::NotAccepted {
                kind,
                delivery,
                request_id,
            } => write!(
                formatter,
                "send iris {} reply not accepted: delivery={delivery} request_id={request_id}",
                kind.as_str()
            ),
            Self::Failed {
                kind,
                state,
                detail,
            } => write_settled(formatter, *kind, "failed", state, detail),
            Self::OutcomeUnknown {
                kind,
                state,
                detail,
                ..
            } => write_settled(formatter, *kind, "outcome_unknown", state, detail),
            Self::RoomNotJoined(kind) => write!(
                formatter,
                "iris {} delivery failed: bot account is not in the room",
                kind.as_str()
            ),
            Self::MissingRequestId { kind, delivery } => write!(
                formatter,
                "confirm iris {} delivery: missing request_id for {delivery} delivery",
                kind.as_str()
            ),
            Self::Status(_) => formatter.write_str("get iris reply status"),
            Self::StatusTimeout(kind) => write!(
                formatter,
                "wait for iris {} delivery: confirmation deadline exceeded",
                kind.as_str()
            ),
        }
    }
}

impl std::error::Error for DeliveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Admission(error)
            | Self::Conflict(error)
            | Self::ReissueExhausted(error)
            | Self::Status(error) => Some(error),
            _ => None,
        }
    }
}

impl Unconfirmed {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::Permanent => "permanent",
            Self::Unknown => "unknown",
            Self::Conflict => "conflict",
        }
    }
}

impl From<&DeliveryError> for Unconfirmed {
    fn from(error: &DeliveryError) -> Self {
        match error {
            DeliveryError::Admission(error)
                if error.is_handoff_denied() || error.is_not_sent() && error.is_retryable() =>
            {
                Self::NotSent
            }
            DeliveryError::Failed { .. } | DeliveryError::NotAccepted { .. } => Self::NotSent,
            DeliveryError::Admission(error) | DeliveryError::Conflict(error)
                if error.is_permanent() =>
            {
                Self::Permanent
            }
            DeliveryError::ReissueExhausted(_)
            | DeliveryError::RoomNotJoined(_)
            | DeliveryError::MissingClientRequestId
            | DeliveryError::MixedImageBatch => Self::Permanent,
            _ => Self::Unknown,
        }
    }
}
