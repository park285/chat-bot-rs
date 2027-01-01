use chatbot_observability::answermetrics::DeliveryPhase;
use chatbot_observability::deliverylatency::Tracker;
use chatbot_platform::digest::log_ref;
use iris_client::{
    ClientRequestId, ReissueFailure, ReplyConflict, ReplyMeta, ReplyPayload, ReplyReceipt,
    ReplyStatusClass, ReplyStatusSnapshot, classify_reply_status, reissued_client_request_id,
    reply_status_room_not_joined, send_with_reissue,
};
use tokio::time::Instant;

use super::failure::{DeliveryError, ReplyKind};
use super::policy::{PollPolicy, RetryPolicy};
use super::transport::{FailureClass, ReplyTransport, TransportError};
use super::{DeliveryOutcome, QUESTION_REPLY, Unconfirmed};

struct PhaseTimer<'a> {
    tracker: Option<&'a Tracker>,
    phase: DeliveryPhase,
    started_at: Instant,
}

impl<'a> PhaseTimer<'a> {
    fn start(tracker: Option<&'a Tracker>, phase: DeliveryPhase) -> Self {
        Self {
            tracker,
            phase,
            started_at: Instant::now(),
        }
    }
}

impl Drop for PhaseTimer<'_> {
    fn drop(&mut self) {
        if let Some(tracker) = self.tracker {
            tracker.since(self.phase, self.started_at);
        }
    }
}

pub(super) struct Delivery<'a, T> {
    pub(super) transport: &'a T,
    pub(super) guard: Option<&'a dyn crate::types::HandoffGuard>,
    pub(super) room: &'a str,
    pub(super) payload: ReplyPayload<'a>,
    pub(super) meta: &'a ReplyMeta,
    pub(super) kind: ReplyKind,
    pub(super) poll: PollPolicy,
    pub(super) tracker: Option<&'a Tracker>,
}

impl<T: ReplyTransport> Delivery<'_, T> {
    pub(super) async fn run(&self, retry: RetryPolicy) -> Result<DeliveryOutcome, DeliveryError> {
        let base = self
            .meta
            .client_request_id
            .as_deref()
            .ok_or(DeliveryError::MissingClientRequestId)?;
        let mut cached = None;
        let mut rate_limited = None;
        let mut sends = 0;
        let mut queries = 0;
        loop {
            let error = match self
                .attempt(base, &mut cached, rate_limited.is_some())
                .await
            {
                Ok(outcome) => return Ok(outcome),
                Err(error) => error,
            };
            let attempt = if cached.is_some() {
                &mut queries
            } else {
                &mut sends
            };
            let Some(delay) = retry.backoff(*attempt, &error) else {
                return Err(self.last_error(base, rate_limited, error));
            };
            let resume_at = Instant::now() + delay;
            if let Some((_, admitted_at)) = &cached
                && resume_at >= *admitted_at + self.poll.timeout()
            {
                return Err(error);
            }
            if matches!(
                &error,
                DeliveryError::Admission(cause) if cause.is_rate_limited() && !cause.is_not_sent()
            ) {
                rate_limited = Some(error);
            } else if rate_limited.is_none()
                && matches!(&error, DeliveryError::Admission(cause) if cause.is_not_sent())
                && let Some(guard) = self.guard
            {
                guard.retrying_unsent();
            }
            tokio::time::sleep_until(resume_at).await;
            *attempt += 1;
        }
    }

    fn last_error(
        &self,
        base: &str,
        rate_limited: Option<DeliveryError>,
        last: DeliveryError,
    ) -> DeliveryError {
        match rate_limited {
            Some(refusal) if Unconfirmed::from(&last) == Unconfirmed::NotSent => {
                tracing::warn!(
                    reply_ref = %log_ref(base),
                    kind = self.kind.into_str(),
                    phase = last.phase().into_str(),
                    failure_class = last.failure_class(),
                    delivery_outcome = "unknown",
                    "iris_reply_unsent_after_rate_limit"
                );
                refusal
            }
            _ => last,
        }
    }

    async fn attempt(
        &self,
        base: &str,
        cached: &mut Option<(ReplyReceipt, Instant)>,
        rate_limited: bool,
    ) -> Result<DeliveryOutcome, DeliveryError> {
        let (accepted, admitted_at) = match cached.take() {
            Some(admitted) => {
                if QUESTION_REPLY.try_get().is_ok() {
                    tracing::info!(
                        reply_ref = %log_ref(base),
                        kind = self.kind.into_str(),
                        "iris_reply_confirmation_retry"
                    );
                }
                admitted
            }
            None => self
                .admit(base, rate_limited)
                .await
                .map(|accepted| (accepted, Instant::now()))
                .map_err(|error| self.admission_error(error))?,
        };
        let outcome = DeliveryOutcome::of(&accepted);
        let _timer = PhaseTimer::start(self.tracker, DeliveryPhase::IrisConfirmation);
        let confirmed = tokio::time::timeout_at(
            admitted_at + self.poll.timeout(),
            self.poll_until_settled(accepted.request_id().as_str(), admitted_at),
        )
        .await
        .unwrap_or(Err(DeliveryError::StatusTimeout(self.kind)));
        *cached = Some((accepted, admitted_at));
        confirmed.map(|()| outcome)
    }

    fn admission_error(&self, error: TransportError) -> DeliveryError {
        match error.conflict() {
            Some(ReplyConflict::FailedBeforeHandoff) => DeliveryError::ReissueExhausted(error),
            Some(ReplyConflict::RoomNotJoined) => DeliveryError::RoomNotJoined {
                phase: DeliveryPhase::IrisAdmission,
                kind: self.kind,
            },
            Some(ReplyConflict::PayloadMismatch | ReplyConflict::AlreadyExists) => {
                DeliveryError::Conflict(error)
            }
            None if !error.invalid_receipt() => DeliveryError::Admission(error),
            _ => DeliveryError::OutcomeUnknown {
                phase: DeliveryPhase::IrisAdmission,
                kind: self.kind,
                state: "outcome_unknown".to_owned(),
                detail: error.to_string(),
            },
        }
    }

    async fn handoff(&self, client_request_id: String) -> Result<ReplyReceipt, TransportError> {
        let meta =
            ReplyMeta::new().with_client_request_id(ClientRequestId::new(client_request_id)?);
        let meta = match &self.meta.thread_id {
            Some(thread) => meta.with_thread_id(thread),
            None => meta,
        };
        if let Some(guard) = self.guard
            && !guard.permits().await
        {
            return Err(TransportError::handoff_denied());
        }
        self.transport
            .send(self.room, self.payload.clone(), &meta)
            .await
    }

    async fn admit(&self, base: &str, rate_limited: bool) -> Result<ReplyReceipt, TransportError> {
        let _timer = PhaseTimer::start(self.tracker, DeliveryPhase::IrisAdmission);
        send_with_reissue(
            base,
            reissued_client_request_id,
            TransportError::is_reissuable,
            |client_request_id, generation| {
                if generation > 0
                    && !rate_limited
                    && let Some(guard) = self.guard
                {
                    guard.retrying_unsent();
                }
                self.handoff(client_request_id)
            },
        )
        .await
        .inspect(|accepted| {
            if QUESTION_REPLY.try_get().is_ok() {
                tracing::info!(
                    reply_ref = %log_ref(base),
                    kind = self.kind.into_str(),
                    duplicate = accepted.duplicate(),
                    "iris_reply_admitted"
                );
            }
        })
        .map_err(|failure| match failure {
            ReissueFailure::Rejected { error, .. } | ReissueFailure::Exhausted { error } => error,
            ReissueFailure::Underivable { conflict, .. } => conflict,
            other => TransportError::new(FailureClass::default(), other.to_string()),
        })
    }

    async fn poll_until_settled(
        &self,
        request_id: &str,
        admitted_at: Instant,
    ) -> Result<(), DeliveryError> {
        loop {
            let status = self
                .transport
                .reply_status(request_id)
                .await
                .map_err(DeliveryError::Status)?;
            if let Some(settled) = settle(self.kind, &status) {
                return settled;
            }
            tokio::time::sleep(self.poll.delay(admitted_at.elapsed())).await;
        }
    }
}

fn settle(kind: ReplyKind, status: &ReplyStatusSnapshot) -> Option<Result<(), DeliveryError>> {
    let detail = || {
        status
            .detail
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    match classify_reply_status(&status.state) {
        ReplyStatusClass::Pending => None,
        ReplyStatusClass::HandoffCompleted => Some(Ok(())),
        ReplyStatusClass::Failed if reply_status_room_not_joined(status) => {
            Some(Err(DeliveryError::RoomNotJoined {
                kind,
                phase: DeliveryPhase::IrisConfirmation,
            }))
        }
        ReplyStatusClass::Failed if status.is_reissuable() => Some(Err(DeliveryError::Failed {
            kind,
            detail: detail(),
            state: status.state.as_str().to_owned(),
        })),
        _ => Some(Err(DeliveryError::OutcomeUnknown {
            phase: DeliveryPhase::IrisConfirmation,
            kind,
            detail: detail(),
            state: status.state.as_str().to_owned(),
        })),
    }
}
