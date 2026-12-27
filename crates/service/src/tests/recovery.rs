mod charged;
mod committed;
mod delivery;
mod draw;
mod ownership;
mod question;
mod receipts;

use chatbot_commands::question::Draft;
use chatbot_features::types::{IncomingMessage, MessageContext};
use chatbot_inbox::{DispatchGate, Inbox, Parts};
use chatbot_inbox::{Outcome, Processing};
use chatbot_quota::usage::{Answer, Content, QuestionSettlement, ReplyState};
use chatbot_state::storage::webhook_inbox::{InboxPolicy, Repository};

use iris_client::webhook::{WebhookRequest, decode_message};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::fixture::{Fixture, ROOM, Setup, USER, message};
use crate::scope::Attribution;
use iris_client::ReplyAcceptedResponse;

pub(super) async fn run(f: &Fixture, message: IncomingMessage) -> Outcome {
    let processing = Processing::default();
    Box::pin(
        Attribution::Message(processing.clone())
            .scope(f.service.handle_incoming(&processing, message)),
    )
    .await;
    let result = processing.settled().await;
    f.until(Fixture::idle).await;
    result
}

async fn scalar(f: &Fixture, sql: &'static str) -> i64 {
    f.state
        .db
        .read(move |conn| {
            let v = conn.query_row(sql, [], |r| r.get::<_, i64>(0))?;
            Ok::<_, sqlitedb::Error>(v)
        })
        .await
        .expect("read scalar")
}

pub(super) async fn assert_value(f: &Fixture, sql: &'static str, expected: i64) {
    assert_eq!(scalar(f, sql).await, expected, "{sql}");
}

async fn reply_state(f: &Fixture, context: &MessageContext) -> ReplyState {
    f.service
        .handle
        .usage
        .load_reply(&context.canonical_message_id)
        .await
        .expect("lookup")
        .expect("reply")
        .state
}

async fn pending_answer(
    f: &Fixture,
    incoming: &IncomingMessage,
    delivered: bool,
) -> MessageContext {
    let handle = &f.service.handle;
    let context = MessageContext::from_incoming(incoming);
    let context = handle
        .resolve_question_session(&context)
        .await
        .expect("resolve");
    stage_answer(f, &context, delivered).await;
    context
}

async fn stage_answer(f: &Fixture, context: &MessageContext, delivered: bool) {
    let handle = &f.service.handle;
    let draft = Draft {
        rich_text: false,
        reply_text: "저장한 응답".into(),
        content: Content::Answer(Box::new(Answer {
            storage_text: "저장한 응답".into(),
            tokens: chatbot_quota::usage::Tokens {
                total: 37,
                ..chatbot_quota::usage::Tokens::default()
            },
            model: "fixture-model".into(),
            ..Answer::default()
        })),
    };
    handle
        .questions
        .stage_reply(context, draft, || {})
        .await
        .expect("stage");
    if delivered {
        let questions = &handle.questions;
        questions
            .settle(
                context.into(),
                QuestionSettlement::Delivered,
                questions.write_deadline(),
            )
            .await
            .expect("mark");
    }
}

#[tokio::test]
async fn shutdown_during_stock_receipt_polling_is_unknown() {
    let f = Fixture::start(Setup {
        stock: true,
        ..Setup::default()
    })
    .await;
    let mut accepted = ReplyAcceptedResponse::default();
    accepted.success = true;
    accepted.delivery = "queued".into();
    accepted.kind = "image".into();
    accepted.request_id = "stock-pending".into();
    accepted.room = ROOM.into();
    f.iris
        .0
        .transport
        .script()
        .responses
        .push_back(Ok(accepted));
    let incoming = message("79031", "!주식 삼성전자");
    f.iris.0.transport.script().wait_for_status = true;
    let processing = Processing::default();
    Box::pin(
        Attribution::Message(processing.clone())
            .scope(f.service.handle_incoming(&processing, incoming)),
    )
    .await;
    f.until(|f| f.iris.0.transport.script().status_started)
        .await;
    let first = f.iris.sent().remove(0);
    assert_eq!(first.kind, "image");
    f.service.handle.pools.for_kind(crate::jobs::STOCK).shut();
    let outcome = processing.settled().await;
    assert_eq!(outcome, Outcome::Unknown);
    assert_eq!(f.iris.sent().len(), 1);
    f.close().await;
}

fn settings() -> chatbot_inbox::Settings {
    chatbot_inbox::Settings {
        workers: 1,
        queue_size: 2,
        job_timeout: Duration::from_secs(120),
        max_queue_age: Duration::from_secs(600),
        cleanup_timeout: Duration::from_secs(15),
        finalize_concurrency: 1,
        finalize_capacity: 3,
        poll_interval: Duration::from_millis(20),
        claim_batch_size: 1,
        retry_base_delay: Duration::from_millis(5),
        max_attempts: 6,
        prune_interval: Duration::from_mins(5),
        prune_batch_size: 100,
        prune_max_batches: 2,
        admit_timeout: Duration::from_secs(30),
    }
}

struct Analytics;

impl chatbot_observability::analytics::Recorder for Analytics {
    fn record(&self, _: chatbot_observability::analytics::Observation) {}
}

const QUESTION: &str = "!질문 저장 응답입니다";

fn request(text: &str) -> WebhookRequest {
    WebhookRequest {
        route: "chatbotrs".into(),
        message_id: "79061".into(),
        text: text.into(),
        room: ROOM.into(),
        sender: "테스트".into(),
        user_id: USER.into(),
        chat_log_id: "790610".into(),
        message_type: "1".into(),
        room_type: iris_client::webhook::ROOM_TYPE_DIRECT_CHAT.into(),
        ..WebhookRequest::default()
    }
}

async fn admit(f: &Fixture, text: &str) -> (Arc<Repository>, IncomingMessage) {
    admit_request(f, &request(text)).await
}

async fn admit_request(
    f: &Fixture,
    request: &WebhookRequest,
) -> (Arc<Repository>, IncomingMessage) {
    let body = tokio_util::bytes::Bytes::from(serde_json::to_vec(request).expect("fixture"));
    let message = decode_message(&body).expect("fixture");
    let policy = InboxPolicy {
        lease: Duration::from_mins(32),
        terminal_retention: Duration::from_hours(192),
    };
    let repo = Arc::new(
        Repository::new(
            Arc::clone(&f.state.db),
            policy,
            Arc::new(chatbot_quota::InboxDrawReconciler),
            chatbot_emoticon::parse::ordering_partition_key,
        )
        .expect("fixture"),
    );
    repo.admit(&message, &body, None).await.expect("fixture");
    let mut incoming = crate::incoming::incoming_message(&message);
    incoming.canonical_message_id = "message:79061".into();
    (repo, incoming)
}

async fn consume(f: &Fixture, repo: Arc<Repository>) {
    let settings = settings();
    let cancel = CancellationToken::new();
    let dispatch_ready = Arc::new(DispatchGate::default());
    dispatch_ready.update(Some(Instant::now() + Duration::from_mins(1)));
    let inbox = Inbox::start(
        Parts {
            repo,
            dispatcher: Arc::new(f.service.clone()),
            analytics: Arc::new(Analytics),
            dispatch_ready,
        },
        settings,
        &cancel,
    )
    .expect("fixture");
    tokio::time::timeout(Duration::from_secs(20), async {
        while scalar(
            f,
            "SELECT count(*) FROM iris_webhook_inbox WHERE status IN ('completed','manual_review')",
        )
        .await
            == 0
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture");
    let deadline = Instant::now() + Duration::from_secs(10);
    inbox.close(deadline).await.expect("fixture");
    inbox.settled(deadline).await.expect("fixture");
}

fn receipt(delivery: &str) -> ReplyAcceptedResponse {
    let mut reply = ReplyAcceptedResponse::default();
    reply.success = true;
    reply.delivery = delivery.to_owned();
    reply.request_id = "first".to_owned();
    reply.kind = "message".to_owned();
    reply.room = ROOM.to_owned();
    reply
}

#[tokio::test]
async fn expired_staged_and_delivered_answers_with_no_turn_proof_require_review() {
    for delivered in [false, true] {
        let f = Fixture::start(Setup::default()).await;
        let (repo, incoming) = admit(&f, QUESTION).await;
        repo.claim(1).await.expect("claim");
        pending_answer(&f, &incoming, delivered).await;
        expire_processing(&f).await;
        consume(&f, repo).await;
        assert_value(&f, "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown' AND payload='{}'", 1).await;
        assert_value(
            &f,
            "SELECT count(*) FROM question_reply_outbox WHERE state IN ('staged','delivered')",
            1,
        )
        .await;
        assert_eq!(f.requests().len(), 0);
        assert_eq!(f.iris.sent().len(), 0);
        f.close().await;
    }
}

#[tokio::test]
async fn provider_disconnect_is_never_replayed_by_notice_failure() {
    use chatbot_openaicompat::fixture::{
        Fixture as Provider, Reply, events, policy as provider_policy, stream,
    };
    for (question, notice) in [
        (QUESTION, None),
        (QUESTION, Some(Ok(receipt("failed")))),
        (QUESTION, Some(Err(super::rejection()))),
        ("!요약", None),
    ] {
        let first = events(&[(
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"partial"}"#,
        )]);
        let incomplete = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{first}"
        );
        let complete = r#"{"type":"response.completed","response":{"model":"gpt-5.6-terra","status":"completed","usage":{"input_tokens":4,"output_tokens":2,"total_tokens":6},"output":[{"type":"message","status":"completed","content":[{"type":"output_text","text":"{\"response_mode\":\"answer\",\"answer_body\":\"고양이 사진입니다\"}"}]}]}}"#;
        let provider = Provider::new(
            provider_policy(1, None),
            vec![
                Reply::Full(incomplete.into_bytes()),
                Reply::Full(stream(&events(&[("response.completed", complete)]))),
            ],
        )
        .await;
        let f = Fixture::start(Setup::default()).await;
        assert!(f.generator.upstream.set(Arc::new(provider.client)).is_ok());

        receipts::summary_source(&f);
        if let Some(notice) = notice {
            f.iris.0.transport.script().responses.push_back(notice);
        }
        let (repo, _) = admit(&f, question).await;
        consume(&f, repo).await;
        assert_value(&f, "SELECT attempts FROM iris_webhook_inbox", 1).await;
        assert_eq!(provider.server.seen(), 1);
        assert_eq!(f.requests().len(), 1);
        assert_value(
            &f,
            "SELECT count(*) FROM question_reply_outbox WHERE reply_kind='answer'",
            0,
        )
        .await;
        assert_value(&f, "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'", 1).await;
        f.close().await;
    }
}

async fn expire_processing(f: &Fixture) {
    f.state.exec(
        "UPDATE iris_webhook_inbox SET created_at=created_at-1925000, available_at=available_at-1925000, updated_at=updated_at-1925000, lease_until=lease_until-1925000",
        vec![],
    ).await.expect("expire");
}

#[tokio::test]
async fn an_explicit_provider_rejection_remains_permanent_after_the_notice() {
    use chatbot_openaicompat::fixture::{Fixture as Provider, Reply, policy, response};
    for command in [QUESTION, "!요약"] {
        let body=br#"{"error":{"message":"declined","type":"invalid_request_error","code":"invalid_value"}}"#;
        let provider =
            Provider::new(policy(1, None), vec![Reply::Full(response(400, &[], body))]).await;
        let f = Fixture::start(Setup::default()).await;
        assert!(f.generator.upstream.set(Arc::new(provider.client)).is_ok());
        receipts::summary_source(&f);
        let (repo, _) = admit(&f, command).await;
        consume(&f, repo).await;
        assert_eq!(provider.server.seen(), 1);
        assert_value(&f,"SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect='provider_rejected'",1).await;
        assert_value(&f,"SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='permanent' AND attempts=1",1).await;
        f.close().await;
    }
}
