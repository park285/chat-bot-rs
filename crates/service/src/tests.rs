mod commands;
mod control;
mod emoticon;
mod fixture;
mod golden;
mod handlers;
mod imagegolden;
mod images;
mod recovery;
mod referenced;
mod replies;
mod split;
mod threads;
mod windows;
mod wiring;

use std::collections::{HashMap, VecDeque};
use std::future::{Future, pending};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chatbot_features::irisreply::{FailureClass, ReplyTransport, Sender, TransportError};
use chatbot_features::types::MessageContext;
use chatbot_observability::{Metrics, Moment, Scrape};
use chatbot_session::messages::Catalog;
use iris_client::webhook::SignatureVersionDiagnostics;
use iris_client::{
    ReplyAcceptedResponse, ReplyMeta, ReplyPayload, ReplyReceipt, ReplyState, ReplyStatusSnapshot,
};

use super::reply::Replies;

const MESSAGES: &str = include_str!("../../../configs/messages.ko.yml");

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    room: String,
    kind: &'static str,
    body: String,
    request_id: String,
    thread_id: String,
    mentions: usize,
}

struct PausedSend {
    ordinal: usize,
    resume: tokio::sync::oneshot::Receiver<()>,
}

#[derive(Clone)]
struct ScriptedReply {
    status: Result<ReplyState, TransportError>,
    duplicate: bool,
}

impl ScriptedReply {
    fn new(state: &str) -> Self {
        Self {
            status: Ok(state.into()),
            duplicate: false,
        }
    }
}

#[derive(Default)]
struct Script {
    failures: VecDeque<bool>,
    responses: VecDeque<Result<ScriptedReply, TransportError>>,
    statuses: HashMap<String, Result<ReplyState, TransportError>>,
    sent: Vec<Sent>,
    hang: bool,
    pause: Option<PausedSend>,
    wait_for_status: bool,
    status_started: bool,
}

#[derive(Default)]
struct Transport(Mutex<Script>);

impl Transport {
    fn failing(pattern: impl IntoIterator<Item = bool>) -> Self {
        Self(Mutex::new(Script {
            failures: pattern.into_iter().collect(),
            ..Script::default()
        }))
    }

    fn hanging() -> Self {
        Self(Mutex::new(Script {
            hang: true,
            ..Script::default()
        }))
    }

    fn pause_send(&self, ordinal: usize) -> tokio::sync::oneshot::Sender<()> {
        let (release, pause) = tokio::sync::oneshot::channel();
        self.script().pause = Some(PausedSend {
            ordinal,
            resume: pause,
        });
        release
    }

    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sent(&self) -> Vec<Sent> {
        self.script().sent.clone()
    }
}

fn rejection() -> TransportError {
    TransportError::new(
        FailureClass {
            permanent: true,
            ..FailureClass::default()
        },
        "rejected by fake transport",
    )
}

impl ReplyTransport for Transport {
    fn send(
        &self,
        room: &str,
        payload: ReplyPayload<'_>,
        meta: &ReplyMeta,
    ) -> impl Future<Output = Result<ReplyReceipt, TransportError>> + Send {
        let (kind, body, mentions) = match &payload {
            ReplyPayload::Text { text, mentions } => {
                ("message", (*text).to_owned(), mentions.len())
            }
            ReplyPayload::RichText { markdown, mentions } => {
                ("message", (*markdown).to_owned(), mentions.len())
            }
            ReplyPayload::Image { .. } | ReplyPayload::MultipleImages { .. } => {
                ("image", String::new(), 0)
            }
            ReplyPayload::File { .. } => ("file", String::new(), 0),
            _ => ("unknown", String::new(), 0),
        };
        let mut script = self.script();
        script.sent.push(Sent {
            room: room.to_owned(),
            kind,
            body,
            request_id: meta.client_request_id.as_deref().unwrap().to_owned(),
            thread_id: meta.thread_id.clone().unwrap_or_default(),
            mentions,
        });
        let failed = script.failures.pop_front().unwrap_or(false);
        let hang = script.hang;
        let ordinal = script.sent.len();
        let pause = script.pause.take_if(|pause| pause.ordinal == ordinal);
        let result = script
            .responses
            .pop_front()
            .unwrap_or_else(|| {
                if failed {
                    Err(rejection())
                } else {
                    Ok(ScriptedReply::new("handoff_completed"))
                }
            })
            .and_then(|reply| {
                let mut accepted = ReplyAcceptedResponse::default();
                accepted.success = true;
                accepted.delivery = "queued".to_owned();
                accepted.request_id = format!("opaque-iris-request-{ordinal}");
                accepted.room = room.to_owned();
                accepted.kind = payload.kind_str().to_owned();
                accepted.duplicate = reply.duplicate.then_some(true);
                script
                    .statuses
                    .insert(accepted.request_id.clone(), reply.status);
                ReplyReceipt::from_response(202, accepted, room, payload.kind_str())
                    .map_err(TransportError::from)
            });
        async move {
            if let Some(pause) = pause {
                pause.resume.await.expect("paused send released");
            }
            if hang {
                pending::<()>().await;
            }
            result
        }
    }

    async fn reply_status(&self, request_id: &str) -> Result<ReplyStatusSnapshot, TransportError> {
        let (wait, state) = {
            let mut script = self.script();
            script.status_started = true;
            (script.wait_for_status, script.statuses[request_id].clone())
        };
        if wait {
            pending::<()>().await;
        }
        let mut snapshot = ReplyStatusSnapshot::default();
        snapshot.request_id = request_id.to_owned();
        snapshot.state = state?;
        Ok(snapshot)
    }
}

fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::from_yaml(MESSAGES).expect("production message catalog"))
}

fn replies(transport: Transport) -> Replies<Transport> {
    Replies::new(
        Sender::new(transport),
        catalog(),
        Arc::new(Metrics::default()),
    )
}

fn sent(replies: &Replies<Transport>) -> Vec<Sent> {
    replies.sender().transport().sent()
}

fn bodies(replies: &Replies<Transport>) -> Vec<String> {
    sent(replies).into_iter().map(|sent| sent.body).collect()
}

fn exposition(metrics: &Metrics) -> String {
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    String::from_utf8(metrics.render(&scrape)).expect("exposition is UTF-8")
}

fn counter(metrics: &Metrics, name: &str) -> u64 {
    exposition(metrics)
        .lines()
        .filter_map(|line| line.strip_prefix(name))
        .filter(|rest| rest.starts_with([' ', '{']))
        .filter_map(|rest| rest.rsplit(' ').next())
        .map(|value| value.parse::<u64>().expect("counter value"))
        .sum()
}

fn meta() -> MessageContext {
    MessageContext {
        room_id: "505".to_owned(),
        user_id: "12345".to_owned(),
        sender_name: "보낸이".to_owned(),
        canonical_message_id: "msg-1".to_owned(),
        ..MessageContext::default()
    }
}
