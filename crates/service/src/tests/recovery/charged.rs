use std::sync::Arc;
use std::time::Duration;

use chatbot_draw::{Creator, ImageSettings};
use chatbot_openaicompat::fixture::{Fixture as Provider, Reply, Server, events, stream};
use chatbot_provider::ai::exchange::fixture::{Reply as StubReply, Stub, http, policy};
use chatbot_vertexai::{Client, GeminiSettings, ImageThinkingLevel};

use super::{Fixture, Setup, USER, admit, assert_value, consume, receipt};
use crate::access::AccessLists;

const NOT_SENT: &str = "failed";
const SENT: &str = "handoff_completed";
const NOT_CONFIRMED: &str = "outcome_unknown";

const NO_IMAGE: &str = r#"{"type":"response.completed","response":{"id":"r","status":"completed","model":"m","output":[]}}"#;
const GROUNDED: &str = r#"{"type":"response.completed","response":{"model":"m","status":"completed","output":[{"type":"web_search_call","status":"completed","action":{"type":"search","query":"q"}},{"type":"message","status":"completed","role":"assistant","content":[{"type":"output_text","text":"{\"visual_facts\":[\"violet face\"],\"uncertainties\":[\"hair\"]}"}]}]}}"#;
const REFUSED: &str = r#"{"candidates":[{"finishReason":"IMAGE_SAFETY"}]}"#;

const PERMANENT: &str = "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='permanent' AND attempts=1";
const UNKNOWN: &str = "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown' AND attempts=1";
const COMPLETED: &str =
    "SELECT count(*) FROM iris_webhook_inbox WHERE status='completed' AND attempts=1";
const COMPLETED_BY_RERUN: &str =
    "SELECT count(*) FROM iris_webhook_inbox WHERE status='completed' AND attempts=2";
const CHARGED: &str = "SELECT count(*) FROM draw_operations WHERE state='failed' AND charged=1";
const UNCHARGED: &str = "SELECT count(*) FROM draw_operations WHERE state='failed' AND charged=0";
const REFUNDED: &str = "SELECT count(*) FROM draw_operations WHERE state='released'";
const USED: &str = "SELECT coalesce(sum(usage_count), 0) FROM image_quota_usage";

#[derive(Clone, Copy, Debug)]
enum Backend {
    Grounded,
    Direct,
}

impl Backend {
    const fn calls(self) -> usize {
        match self {
            Self::Grounded => 2,
            Self::Direct => 1,
        }
    }
}

enum Images {
    Grounded(Server),
    Direct(Stub),
}

impl Images {
    fn calls(&self) -> usize {
        match self {
            Self::Grounded(server) => server.seen(),
            Self::Direct(stub) => stub.captured().len(),
        }
    }
}

fn settings() -> ImageSettings {
    ImageSettings {
        model: "image-model".to_owned(),
        edit_model: "image-edit-model".to_owned(),
        size: "1024x1536".to_owned(),
        aspect_ratio: String::new(),
        thinking_level: ImageThinkingLevel::Medium,
        quality: "high".to_owned(),
        moderation: "low".to_owned(),
        grounding_timeout: Duration::from_secs(5),
    }
}

async fn grounded(bodies: &[&str]) -> (Creator, Images) {
    let replies = bodies
        .iter()
        .map(|body| Reply::Full(stream(&events(&[("response.completed", body)]))))
        .collect();
    let provider = Provider::new(policy(1, None), replies).await;
    let client = Arc::new(provider.client);
    (
        Creator::new(Arc::clone(&client), client, settings()),
        Images::Grounded(provider.server),
    )
}

async fn direct() -> (Creator, Images) {
    let stub = Stub::start(vec![StubReply::json(200, REFUSED)]).await;
    let gemini = GeminiSettings {
        base_url: &stub.url,
        api_key: "fixture-key",
        model: "image-model",
        thinking_level: "low",
    };
    let client = Client::gemini(gemini, http(), policy(1, None)).expect("gemini client");
    (
        Creator::gemini(Arc::new(client), settings()),
        Images::Direct(stub),
    )
}

async fn failing(backend: Backend) -> (Creator, Images) {
    match backend {
        Backend::Grounded => grounded(&[GROUNDED, NO_IMAGE]).await,
        Backend::Direct => direct().await,
    }
}

fn setup(creator: Creator) -> Setup {
    let mut options = super::super::fixture::options();
    options.draw.enabled = true;
    Setup {
        options,
        creator: Some(creator),
        ..Setup::default()
    }
}

async fn draw(f: &Fixture, deliveries: &[&str]) {
    let (repo, _) = admit(f, "!그림 보라색 고양이").await;
    let receipts = deliveries.iter().map(|delivery| Ok(receipt(delivery)));
    f.iris.0.transport.script().responses.extend(receipts);
    consume(f, repo).await;
}

async fn assert_failed_draw(backend: Backend, deliveries: &[&str], settled: &'static str) {
    let (creator, images) = failing(backend).await;
    let f = Fixture::start(setup(creator)).await;
    draw(&f, deliveries).await;
    assert_value(&f, settled, 1).await;
    assert_charged_once(&f).await;
    assert_eq!(images.calls(), backend.calls(), "{backend:?}");
    f.close().await;
}

async fn assert_charged_once(f: &Fixture) {
    assert_value(f, CHARGED, 1).await;
    assert_value(f, USED, 1).await;
    assert_eq!(f.iris.sent().len(), 3);
}

#[tokio::test]
async fn an_unsent_notice_of_a_charged_failure_goes_to_review_without_a_second_draw() {
    for backend in [Backend::Grounded, Backend::Direct] {
        assert_failed_draw(backend, &[SENT, NOT_SENT], PERMANENT).await;
    }
}

#[tokio::test]
async fn an_unsent_notice_of_an_exempt_failure_also_goes_to_review() {
    for backend in [Backend::Grounded, Backend::Direct] {
        let (creator, images) = failing(backend).await;
        let f = Fixture::start(Setup {
            access: AccessLists::new(&[], &[], &[], &[USER]),
            ..setup(creator)
        })
        .await;
        draw(&f, &[SENT, NOT_SENT]).await;
        assert_value(&f, PERMANENT, 1).await;
        assert_value(&f, UNCHARGED, 1).await;
        assert_value(&f, USED, 0).await;
        assert_eq!(images.calls(), backend.calls(), "{backend:?}");
        f.close().await;
    }
}

#[tokio::test]
async fn a_delivered_notice_of_a_charged_failure_completes_the_draw() {
    for backend in [Backend::Grounded, Backend::Direct] {
        assert_failed_draw(backend, &[SENT, SENT], COMPLETED).await;
    }
}

#[tokio::test]
async fn an_unconfirmed_notice_of_a_charged_failure_stays_unknown() {
    for backend in [Backend::Grounded, Backend::Direct] {
        assert_failed_draw(backend, &[SENT, NOT_CONFIRMED], UNKNOWN).await;
    }
}

#[tokio::test]
async fn an_unsent_remaining_count_after_a_delivered_notice_still_completes() {
    for (backend, settled) in [
        (Backend::Grounded, COMPLETED),
        (Backend::Direct, COMPLETED_BY_RERUN),
    ] {
        assert_failed_draw(backend, &[SENT, SENT, NOT_SENT], settled).await;
    }
}

#[tokio::test]
async fn an_unsent_notice_of_a_refunded_grounded_draw_stays_unknown() {
    let (creator, images) = grounded(&[NO_IMAGE]).await;
    let f = Fixture::start(setup(creator)).await;
    draw(&f, &[SENT, NOT_SENT]).await;
    assert_value(&f, UNKNOWN, 1).await;
    assert_value(&f, REFUNDED, 1).await;
    assert_value(&f, USED, 0).await;
    assert_eq!(images.calls(), 1);
    f.close().await;
}

async fn require_committable_draw_states(f: &Fixture) {
    for sql in [
        "CREATE TABLE permitted (state TEXT PRIMARY KEY)",
        "CREATE TABLE commit_probe (state TEXT REFERENCES permitted(state) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TRIGGER check_draw_commit AFTER UPDATE OF state ON draw_operations
         WHEN NEW.state IN ('provider_started', 'outcome_unknown')
         BEGIN INSERT INTO commit_probe VALUES (NEW.state); END",
    ] {
        f.state
            .exec(sql, vec![])
            .await
            .expect("deferred constraint");
    }
}

#[tokio::test]
async fn an_unconfirmed_start_with_a_committed_unknown_result_keeps_the_charge() {
    let (creator, images) = direct().await;
    let f = Fixture::start(setup(creator)).await;
    require_committable_draw_states(&f).await;
    f.state
        .exec("INSERT INTO permitted VALUES ('outcome_unknown')", vec![])
        .await
        .expect("allow the second commit");
    draw(&f, &[SENT, SENT, SENT]).await;
    assert_value(&f, UNKNOWN, 1).await;
    assert_value(
        &f,
        "SELECT count(*) FROM commit_probe WHERE state = 'outcome_unknown'",
        1,
    )
    .await;
    assert_value(&f, USED, 1).await;
    assert_eq!(images.calls(), 0);
    let sent = f.iris.sent();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[1].request_id.contains("draw-outcome-unknown"));
    assert!(sent[2].request_id.contains("draw-quota"));
    f.close().await;
}

#[tokio::test]
async fn unconfirmed_start_and_settlement_cannot_announce_a_refundable_charge() {
    let (creator, images) = direct().await;
    let f = Fixture::start(setup(creator)).await;
    require_committable_draw_states(&f).await;
    draw(&f, &[SENT, SENT]).await;
    assert_value(&f, UNKNOWN, 1).await;
    assert_value(&f, USED, 1).await;
    assert_eq!(images.calls(), 0);
    f.state
        .exec("UPDATE draw_operations SET claim_expires_at = 0", vec![])
        .await
        .expect("expire reservation");
    let expired = chatbot_quota::expire_due_draw_claims(&f.state.db, 1, None)
        .await
        .expect("sweep reservation");
    assert_eq!(expired, 1);
    assert_value(&f, REFUNDED, 1).await;
    assert_value(&f, USED, 0).await;
    let sent = f.iris.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].request_id.contains("draw-outcome-unknown"));
    f.close().await;
}

#[tokio::test]
async fn an_unsent_notice_of_a_refunded_ungrounded_draw_is_still_sent_by_a_rerun() {
    let (creator, images) = direct().await;
    let f = Fixture::start(setup(creator)).await;
    f.state
        .exec(
            "CREATE TRIGGER fail_start BEFORE UPDATE OF state ON draw_operations WHEN NEW.state='provider_started' BEGIN SELECT RAISE(ABORT,'fixture'); END",
            vec![],
        )
        .await
        .expect("fault");
    draw(&f, &[SENT, NOT_SENT]).await;
    assert_value(&f, COMPLETED_BY_RERUN, 1).await;
    assert_value(&f, REFUNDED, 1).await;
    assert_value(&f, USED, 0).await;
    assert_eq!(images.calls(), 0);
    assert_eq!(f.iris.sent().len(), 6);
    f.close().await;
}
