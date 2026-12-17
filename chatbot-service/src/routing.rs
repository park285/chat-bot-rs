use chatbot_features::types::IncomingMessage;
use chatbot_platform::irisroute::Role;
use chatbot_platform::jsonstrict::{self, JsonObject};
use chatbot_platform::observability::labels::FeedDegraded;
use chatbot_platform::observability::{Event, Metrics};
use chatbot_state::inbox::{Job, Outcome};
use iris_client::webhook::{
    EVENT_TYPE_KAKAO_FEED, KAKAO_FEED_SCHEMA_VERSION, KAKAO_FEED_STATUS_DECODE_ERROR,
    KAKAO_FEED_STATUS_SCHEMA_ERROR, KAKAO_FEED_STATUS_UNKNOWN, Message, MessageContext,
};
use serde::Deserialize;

use super::incoming::incoming_message;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    Rejected(Outcome),
    Observer(IncomingMessage),
    Primary(IncomingMessage),
}

pub fn route_job(metrics: &Metrics, job: &Job) -> Routed {
    let mut incoming = incoming_message(&job.message);
    incoming.inbox_admitted_at = Some(job.timing.admitted_at);
    incoming.processing_started_at = Some(job.timing.started_at);
    job.message_id
        .trim()
        .clone_into(&mut incoming.canonical_message_id);
    if incoming.canonical_message_id.is_empty() {
        tracing::warn!(
            room = %incoming.room_id,
            route_present = !incoming.route.is_empty(),
            "iris_message_identity_missing"
        );
        return Routed::Rejected(Outcome::Permanent);
    }
    match Role::classify(&incoming.route) {
        Some(Role::Primary) => Routed::Primary(incoming),
        Some(Role::Observer) => Routed::Observer(incoming),
        None => {
            tracing::warn!(
                reason = "unknown_route",
                route_present = !incoming.route.is_empty(),
                "iris_webhook_route_rejected"
            );
            metrics.count(Event::IrisWebhookRouteRejected);
            Routed::Rejected(Outcome::Success)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    NotFeed,
    Rejected,
    Observed,
}

pub fn observe_feed(metrics: &Metrics, message: &Message) -> Feed {
    let context = MessageContext::new(message);
    if context.event_type() != EVENT_TYPE_KAKAO_FEED {
        return Feed::NotFeed;
    }
    if Role::classify(context.route()) != Some(Role::Primary) {
        tracing::warn!(
            reason = "kakao_feed_non_primary_route",
            route_present = !context.route().is_empty(),
            "iris_webhook_route_rejected"
        );
        metrics.count(Event::IrisWebhookRouteRejected);
        return Feed::Rejected;
    }
    metrics.count(Event::KakaoFeedEvent);
    let status = context.event_status();
    let schema_version = context.event_schema_version();
    let feed_type = context
        .event_payload()
        .and_then(|payload| feed_type(payload.get()));
    tracing::info!(
        status,
        kind = context.event_kind(),
        room = context.room_id(),
        schema_version = schema_version.unwrap_or_default(),
        feed_type,
        "kakao_feed_event_received"
    );
    if schema_version == Some(KAKAO_FEED_SCHEMA_VERSION)
        && let Some(degraded) = degraded_status(status)
    {
        metrics.observe_kakao_feed_degraded(degraded);
    }
    Feed::Observed
}

fn degraded_status(status: &str) -> Option<FeedDegraded> {
    match status {
        KAKAO_FEED_STATUS_UNKNOWN => Some(FeedDegraded::Unknown),
        KAKAO_FEED_STATUS_SCHEMA_ERROR => Some(FeedDegraded::SchemaError),
        KAKAO_FEED_STATUS_DECODE_ERROR => Some(FeedDegraded::DecodeError),
        _ => None,
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FeedEnvelope {
    #[serde(rename = "feedType")]
    feed_type: Option<i64>,
}

pub fn feed_type(payload: &str) -> Option<i64> {
    jsonstrict::from_str::<JsonObject<FeedEnvelope>>(payload)
        .ok()?
        .0
        .feed_type
}
