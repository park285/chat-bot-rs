mod delivery;
mod golden;
mod images;
mod reply;
mod retry;

use std::collections::VecDeque;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_observability::answermetrics::DeliveryPhase;
use chatbot_observability::deliverylatency::{Observer, Tracker};
use iris_client::{
    ReplyAcceptedResponse, ReplyConflict, ReplyMeta, ReplyPayload, ReplyReceipt,
    ReplyStatusSnapshot,
};

use super::{FailureClass, ReplyTransport, TransportError};

const BASE_ID: &str = "chatbotrs:v1:42:answer:0";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    room: String,
    kind: &'static str,
    body: String,
    images: usize,
    image_content_type: Option<String>,
    meta: ReplyMeta,
}

#[derive(Default)]
struct Script {
    sends: VecDeque<Result<ReplyAcceptedResponse, TransportError>>,
    statuses: VecDeque<Result<ReplyStatusSnapshot, TransportError>>,
    sent: Vec<Sent>,
    polled: Vec<String>,
}

#[derive(Default)]
struct FakeTransport {
    script: Mutex<Script>,
}

impl FakeTransport {
    fn with(
        sends: impl IntoIterator<Item = Result<ReplyAcceptedResponse, TransportError>>,
        statuses: impl IntoIterator<Item = Result<ReplyStatusSnapshot, TransportError>>,
    ) -> Self {
        Self {
            script: Mutex::new(Script {
                sends: sends.into_iter().collect(),
                statuses: statuses.into_iter().collect(),
                ..Script::default()
            }),
        }
    }

    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sent(&self) -> Vec<Sent> {
        self.script().sent.clone()
    }

    fn sent_ids(&self) -> Vec<String> {
        self.sent()
            .into_iter()
            .map(|sent| sent.meta.client_request_id.unwrap().into_string())
            .collect()
    }

    fn polled(&self) -> usize {
        self.script().polled.len()
    }
}

fn describe(payload: &ReplyPayload<'_>) -> (String, usize, Option<String>) {
    match payload {
        ReplyPayload::Text { text, .. } | ReplyPayload::RichText { markdown: text, .. } => {
            ((*text).to_owned(), 0, None)
        }
        ReplyPayload::Image { data, content_type } => (
            String::from_utf8_lossy(data).into_owned(),
            1,
            content_type.as_ref().map(|ct| ct.as_str().to_owned()),
        ),
        ReplyPayload::MultipleImages { images } => (String::new(), images.len(), None),
        _ => (String::new(), 0, None),
    }
}

impl ReplyTransport for FakeTransport {
    fn send(
        &self,
        room: &str,
        payload: ReplyPayload<'_>,
        meta: &ReplyMeta,
    ) -> impl Future<Output = Result<ReplyReceipt, TransportError>> + Send {
        let (body, images, image_content_type) = describe(&payload);
        let kind = match payload.kind_str() {
            "text" => "message",
            "image_multiple" => "image",
            other => other,
        };
        let mut script = self.script();
        script.sent.push(Sent {
            room: room.to_owned(),
            kind,
            body,
            images,
            image_content_type,
            meta: meta.clone(),
        });
        ready(
            script
                .sends
                .pop_front()
                .unwrap_or_else(|| Err(failure(FailureClass::default(), "unscripted send")))
                .and_then(|mut response| {
                    response.kind = payload.kind_str().to_owned();
                    ReplyReceipt::from_response(202, response, room, payload.kind_str())
                        .map_err(TransportError::from)
                }),
        )
    }

    fn reply_status(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<ReplyStatusSnapshot, TransportError>> + Send {
        let mut script = self.script();
        script.polled.push(request_id.to_owned());
        ready(match script.statuses.len() {
            0 => Err(failure(FailureClass::default(), "unscripted status")),
            1 => script.statuses[0].clone(),
            _ => script.statuses.pop_front().expect("scripted status"),
        })
    }
}

fn failure(class: FailureClass, message: &str) -> TransportError {
    TransportError::new(class, message)
}

fn retryable(retry_after: Duration) -> TransportError {
    failure(
        FailureClass {
            retryable: true,
            retry_after,
            ..FailureClass::default()
        },
        "503 service unavailable",
    )
}

fn permanent() -> TransportError {
    failure(
        FailureClass {
            permanent: true,
            ..FailureClass::default()
        },
        "409 conflict without code",
    )
}

fn conflict(code: ReplyConflict) -> TransportError {
    TransportError::new(
        FailureClass {
            permanent: true,
            conflict: Some(code),
            ..FailureClass::default()
        },
        format!("{code:?}"),
    )
}

fn accepted(delivery: &str, request_id: &str) -> ReplyAcceptedResponse {
    let mut response = ReplyAcceptedResponse::default();
    response.success = true;
    response.delivery = delivery.to_owned();
    response.request_id = request_id.to_owned();
    response.room = "100".to_owned();
    response
}

fn status(request_id: &str, state: &str) -> ReplyStatusSnapshot {
    let mut snapshot = ReplyStatusSnapshot::default();
    snapshot.request_id = request_id.to_owned();
    snapshot.state = state.into();
    snapshot
}

type Observation = (Option<DeliveryPhase>, Duration);

#[derive(Default)]
struct Phases {
    observed: Mutex<Vec<Observation>>,
}

impl Phases {
    fn tracker(self: &Arc<Self>) -> Tracker {
        Tracker::start(Arc::clone(self) as Arc<dyn Observer>)
    }

    fn observed(&self) -> Vec<Observation> {
        self.observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Observer for Phases {
    fn observe_answer_post_generation(&self, duration: Duration) {
        self.observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((None, duration));
    }

    fn observe_answer_delivery_phase(&self, phase: DeliveryPhase, duration: Duration) {
        self.observed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((Some(phase), duration));
    }
}

fn not_sent() -> TransportError {
    use iris_client::{Error, ErrorKind};
    TransportError::from(Error::from_kind(ErrorKind::NotSent {
        message: "connect refused".into(),
        cause: Some(Box::new(Error::from_kind(ErrorKind::Retryable))),
    }))
}
