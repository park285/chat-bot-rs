use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_platform::observability::{Metrics, WebhookObserver};
use chatbot_state::inbox::{Diagnostics, TransitionLabel};
use chatbot_state::storage::webhook_inbox::DeadReason;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderMap, HeaderValue, StatusCode};
use iris_client::webhook::{Metrics as _, SignatureVersionDiagnostics};

use super::super::auth::BearerToken;
use super::super::metrics::Exposition;

fn diagnostics() -> Diagnostics {
    let counts = [3, 1, 2, 0, 0, 4, 0];
    Diagnostics {
        transitions: std::array::from_fn(|index| (TransitionLabel::ALL[index], counts[index])),
        dead_reasons: [
            (DeadReason::Permanent, 1),
            (DeadReason::MaxAttempts, 1),
            (DeadReason::DecodeFailure, 0),
            (DeadReason::OutcomeUnknown, 0),
        ],
        dead_rows: 2,
        unresolved_dead_rows: 1,
        oldest_retry_age: Duration::from_millis(1500),
        oldest_dead_age: Duration::from_hours(336),
        local_buffered_depth: 3,
        oldest_local_buffered_age: Duration::ZERO,
    }
}

const INBOX_TEXT: &str = "# HELP chat_bot_worker_inbox_transitions_total Durable webhook inbox storage transitions by bounded kind.
# TYPE chat_bot_worker_inbox_transitions_total counter
chat_bot_worker_inbox_transitions_total{transition=\"succeeded\"} 3
chat_bot_worker_inbox_transitions_total{transition=\"retry\"} 1
chat_bot_worker_inbox_transitions_total{transition=\"dead\"} 2
chat_bot_worker_inbox_transitions_total{transition=\"stale\"} 0
chat_bot_worker_inbox_transitions_total{transition=\"claim_lost\"} 0
chat_bot_worker_inbox_transitions_total{transition=\"failed\"} 4
chat_bot_worker_inbox_transitions_total{transition=\"released\"} 0
# HELP chat_bot_worker_inbox_dead_total Durable webhook inbox dead-letter transitions by bounded reason.
# TYPE chat_bot_worker_inbox_dead_total counter
chat_bot_worker_inbox_dead_total{reason=\"permanent\"} 1
chat_bot_worker_inbox_dead_total{reason=\"max_attempts\"} 1
chat_bot_worker_inbox_dead_total{reason=\"decode_failure\"} 0
chat_bot_worker_inbox_dead_total{reason=\"outcome_unknown\"} 0
# HELP chat_bot_worker_inbox_local_buffer_depth Locally claimed webhook inbox items waiting for handler start, excluding running attempts. Not additive with the independently sampled shared eligible depth.
# TYPE chat_bot_worker_inbox_local_buffer_depth gauge
chat_bot_worker_inbox_local_buffer_depth 3
# HELP chat_bot_worker_inbox_local_buffer_oldest_age_seconds Seconds since claim eligibility of the oldest locally buffered webhook inbox item, excluding running attempts.
# TYPE chat_bot_worker_inbox_local_buffer_oldest_age_seconds gauge
chat_bot_worker_inbox_local_buffer_oldest_age_seconds 0
# HELP chat_bot_worker_inbox_dead_rows Current durable webhook inbox rows retained in the dead state.
# TYPE chat_bot_worker_inbox_dead_rows gauge
chat_bot_worker_inbox_dead_rows 2
# HELP chat_bot_worker_inbox_unresolved_dead_rows Current durable webhook inbox dead rows without an operational resolution.
# TYPE chat_bot_worker_inbox_unresolved_dead_rows gauge
chat_bot_worker_inbox_unresolved_dead_rows 1
# HELP chat_bot_worker_inbox_oldest_retry_age_seconds Seconds since admission (created_at) of the oldest durable webhook inbox row waiting in retry.
# TYPE chat_bot_worker_inbox_oldest_retry_age_seconds gauge
chat_bot_worker_inbox_oldest_retry_age_seconds 1.5
# HELP chat_bot_worker_inbox_oldest_dead_age_seconds Seconds since the terminal transition (completed_at) of the oldest retained durable webhook inbox dead row.
# TYPE chat_bot_worker_inbox_oldest_dead_age_seconds gauge
chat_bot_worker_inbox_oldest_dead_age_seconds 1.2096e+06
";

fn exposition(inbox: Option<Diagnostics>) -> (Arc<Metrics>, Exposition) {
    let metrics = Arc::new(Metrics::default());
    let exposition = Exposition {
        webhook: Arc::clone(&metrics),
        signatures: Box::new(|| SignatureVersionDiagnostics {
            v3_validated: 7,
            unknown_rejected: 2,
            malformed_rejected: 1,
        }),
        inbox: inbox.map(|diagnostics| {
            Box::new(move || diagnostics.clone()) as Box<dyn Fn() -> Diagnostics + Send + Sync>
        }),
        registry: None,
    };
    (metrics, exposition)
}

#[tokio::test]
async fn inbox_diagnostics_render_in_a_fixed_order() {
    let (_, exposition) = exposition(Some(diagnostics()));
    let text = String::from_utf8(exposition.render(SystemTime::now()).await).expect("utf8");
    let start = text
        .find("# HELP chat_bot_worker_inbox_transitions_total")
        .expect("inbox families");
    let end = start + INBOX_TEXT.len();
    assert_eq!(&text[start..end], INBOX_TEXT);
    assert!(
        text[end..].starts_with("# HELP chat_bot_valkey_observation_success "),
        "{text}"
    );
}

#[tokio::test]
async fn unbound_inbox_omits_inbox_families_and_keeps_signature_counters() {
    let (_, exposition) = exposition(None);
    let text = String::from_utf8(exposition.render(SystemTime::now()).await).expect("utf8");
    assert!(!text.contains("chat_bot_worker_inbox"));
    assert!(text.contains(
        "# HELP chat_bot_webhook_signature_malformed_rejected_total Total webhook requests rejected for a malformed signature version.\n# TYPE chat_bot_webhook_signature_malformed_rejected_total counter\nchat_bot_webhook_signature_malformed_rejected_total 1\n"
    ));
    assert!(text.contains("\nchat_bot_webhook_signature_v3_validated_total 7\n"));
}

const HANDLER_TEXT: &str = "# HELP chat_bot_webhook_handler_duration_seconds Webhook durable admission duration in seconds.
# TYPE chat_bot_webhook_handler_duration_seconds histogram
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.005\"} 1
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.01\"} 2
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.025\"} 2
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.05\"} 3
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.1\"} 4
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.25\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"0.5\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"1\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"2.5\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"5\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"10\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"30\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"60\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"120\"} 5
chat_bot_webhook_handler_duration_seconds_bucket{le=\"+Inf\"} 6
chat_bot_webhook_handler_duration_seconds_sum 200.33750000099997
chat_bot_webhook_handler_duration_seconds_count 6
";

#[tokio::test]
async fn webhook_histograms_accumulate_cumulative_buckets() {
    let (metrics, exposition) = exposition(None);
    let observer = WebhookObserver(metrics);
    observer.observe_request();
    observer.observe_accepted();
    for elapsed in [
        Duration::from_millis(30),
        Duration::from_secs(200),
        Duration::from_millis(100),
        Duration::from_millis(200),
        Duration::from_nanos(1),
        Duration::from_micros(7500),
    ] {
        observer.observe_handler_duration(elapsed);
    }
    observer.observe_decode_latency(Duration::from_millis(3));
    let text = String::from_utf8(exposition.render(SystemTime::now()).await).expect("utf8");
    assert!(text.contains(HANDLER_TEXT), "{text}");
    for line in [
        "chat_bot_webhook_requests_total 1",
        "chat_bot_webhook_accepted_total 1",
        "chat_bot_webhook_decode_latency_seconds_sum 0.003",
        "chat_bot_webhook_decode_latency_seconds_count 1",
    ] {
        assert!(
            text.lines().any(|candidate| candidate == line),
            "{line} missing from {text}"
        );
    }
}

#[test]
fn unavailable_worker_registry_answers_503_json() {
    let (_, exposition) = exposition(None);
    let token = BearerToken::new("secret");
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret"));
    let response = exposition.workers(&token, &headers);
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response.headers().get(CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json"))
    );
    assert_eq!(
        response.body().as_ref(),
        br#"{"errorCode":"worker_registry_unavailable"}"#
    );
    let denied = exposition.workers(&token, &HeaderMap::new());
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
}
