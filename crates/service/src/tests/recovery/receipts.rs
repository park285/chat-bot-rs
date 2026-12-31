use chatbot_commands::chatstats::PENDING_SUMMARY_KEY;
use chatbot_commands::question::Draft;
use chatbot_features::types::MessageContext;
use chatbot_quota::usage::{Content, QuestionSettlement};
use chatbot_state::storage::webhook_inbox::CommandEffect;
use std::assert_matches;

use super::{
    Fixture, Setup, admit, assert_value, consume, expire_processing, pending_answer, scalar,
};

#[tokio::test]
async fn confirmed_answer_recovers_locally_only_with_matching_turn_and_usage() {
    for valid_ledger in [true, false] {
        let f = Fixture::start(Setup::default()).await;
        let (repo, incoming) = admit(&f, super::QUESTION).await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let context = pending_answer(&f, &incoming, true).await;
        record_turn(&f, &context, valid_ledger).await;
        expire_processing(&f).await;
        let late = repo
            .settle(
                &item,
                chatbot_state::storage::webhook_inbox::Settlement::Succeeded,
                None,
            )
            .await;
        assert_matches!(
            late,
            Err(chatbot_state::storage::webhook_inbox::Error::ClaimLost)
        );
        consume(&f, repo).await;
        let finalized = scalar(&f, "SELECT count(*) FROM question_reply_outbox WHERE state='finalized' AND storage_text=''").await;
        let complete = scalar(
            &f,
            "SELECT count(*) FROM iris_webhook_inbox WHERE status='completed' AND payload='{}'",
        )
        .await;
        let markers = scalar(
            &f,
            "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges'",
        )
        .await;
        assert_eq!(
            (finalized, complete, markers),
            if valid_ledger { (1, 1, 1) } else { (0, 0, 2) }
        );
        assert_value(
            &f,
            "SELECT count(*) FROM session_metadata WHERE turn_count=1",
            1,
        )
        .await;
        assert_value(
            &f,
            "SELECT count(*) FROM session_context_items WHERE item_key='unrelated'",
            1,
        )
        .await;
        assert_eq!(f.requests().len(), 0);
        assert_eq!(f.iris.sent().len(), 0);
        f.close().await;
    }
}

#[tokio::test]
async fn confirmed_summary_after_restart_commits_its_position_without_replaying_the_message() {
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, super::QUESTION).await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    repo.effect_claim(&item)
        .begin(&incoming.canonical_message_id, CommandEffect::Summary, None)
        .await
        .expect("generation");
    f.state.exec(
        "INSERT INTO chat_summary_deliveries(canonical_message_id,client_request_id,inbox_id,room_id,user_id,thread_id,target_cursor,expected_revision,operation,state,updated_at)
         SELECT message_id, 'fixture', id, '505','12345','',83,0,'advance','confirmed',updated_at FROM iris_webhook_inbox",
        vec![],
    ).await.expect("confirmed receipt");
    expire_processing(&f).await;
    consume(&f, repo).await;
    assert_value(&f, "SELECT last_message_id FROM chat_summary_cursors", 83).await;
    assert_value(
        &f,
        "SELECT count(*) FROM chat_summary_deliveries WHERE state='applied'",
        1,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM iris_webhook_inbox WHERE status='completed'",
        1,
    )
    .await;
    assert_eq!(f.requests().len(), 0);
    assert_eq!(f.iris.sent().len(), 0);
    f.state
        .exec("DELETE FROM iris_webhook_inbox", vec![])
        .await
        .expect("prune");
    assert_value(&f, "SELECT count(*) FROM chat_summary_deliveries", 0).await;
    f.close().await;
}

#[tokio::test]
async fn delivered_and_finalized_long_text_notices_recover_as_permanent() {
    for cleared in [false, true] {
        let f = Fixture::start(Setup::default()).await;
        let (repo, incoming) = admit(&f, super::QUESTION).await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let context = MessageContext::from_incoming(&incoming);
        let questions = &f.service.handle.questions;
        let draft = Draft {
            rich_text: false,
            reply_text: "안내".to_owned(),
            content: Content::Notice,
        };
        questions
            .stage_reply(&context, draft, || {})
            .await
            .expect("notice");
        repo.effect_claim(&item)
            .begin(
                &incoming.canonical_message_id,
                CommandEffect::LongText,
                None,
            )
            .await
            .expect("sending");
        let settle = |settlement| {
            questions.settle((&context).into(), settlement, questions.write_deadline())
        };
        settle(QuestionSettlement::Delivered)
            .await
            .expect("delivered");
        if cleared {
            settle(QuestionSettlement::Cleared).await.expect("cleared");
        }
        expire_processing(&f).await;
        consume(&f, repo).await;
        assert_value(&f, "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='permanent'", 1).await;
        assert_value(
            &f,
            "SELECT count(*) FROM question_reply_outbox WHERE state='finalized'",
            1,
        )
        .await;
        assert_eq!(f.requests().len(), 0);
        assert_eq!(f.iris.sent().len(), 0);
        f.close().await;
    }
}

async fn commit_turn(f: &Fixture, context: &MessageContext) {
    let exchange = chatbot_session::Exchange {
        session_id: &context.active_session_id,
        room_id: &context.room_id,
        user_id: &context.user_id,
        idempotency_key: &context.canonical_message_id,
        prompt: "원문",
        answer: "저장한 응답",
        usage: chatbot_provider::ai::TokenUsage {
            total: 37,
            ..chatbot_provider::ai::TokenUsage::default()
        },
        model: "fixture-model",
        persona: None,
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    f.service
        .handle
        .memory
        .commit_turn(&exchange, deadline, |_, _| Ok(()))
        .await
        .expect("record");
}

async fn record_turn(f: &Fixture, context: &MessageContext, valid_ledger: bool) {
    commit_turn(f, context).await;
    f.state.exec(
        "INSERT INTO session_context_parts(session_id, part, body) SELECT session_id, 'applied_exchanges', '' FROM session_metadata",
        vec![],
    ).await.expect("legacy markers");
    f.state.exec(
        "INSERT INTO session_context_items(session_id, part, item_key, body) SELECT session_id, 'applied_exchanges', key, '' FROM session_metadata CROSS JOIN (SELECT 'unrelated' AS key UNION ALL SELECT canonical_message_id FROM question_reply_outbox)",
        vec![],
    ).await.expect("legacy keys");
    if !valid_ledger {
        f.state
            .exec("UPDATE ai_usage_ledger SET token_count=38", vec![])
            .await
            .expect("mismatch");
    }
}

#[tokio::test]
async fn a_failed_turn_count_rolls_back_the_pinned_exchange_and_retry_applies_it_once() {
    let f = Fixture::start(Setup::default()).await;
    let input = super::message("8219", "!질문 원문");
    let context = pending_answer(&f, &input, true).await;
    f.state
        .exec("UPDATE session_metadata SET pinned=1", vec![])
        .await
        .expect("pin");
    f.state.exec(
        "CREATE TRIGGER fail_count BEFORE INSERT ON session_turn_applications BEGIN SELECT RAISE(ABORT,'count failed'); END",
        vec![],
    ).await.expect("fault");
    super::run(&f, input.clone()).await;
    assert_value(&f, "SELECT count(*) FROM session_context_items", 0).await;
    assert_value(&f, "SELECT count(*) FROM session_turn_applications", 0).await;
    assert_value(&f, "SELECT turn_count FROM session_metadata", 0).await;
    assert_eq!(
        super::reply_state(&f, &context).await,
        chatbot_quota::usage::ReplyState::Delivered
    );
    f.state
        .exec("DROP TRIGGER fail_count", vec![])
        .await
        .expect("restore");
    assert_eq!(super::run(&f, input).await, chatbot_inbox::Outcome::Success);
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_items WHERE part='recent'",
        2,
    )
    .await;
    assert_value(&f, "SELECT turn_count FROM session_metadata", 1).await;
    assert_value(&f, "SELECT count(*) FROM session_turn_applications", 1).await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_parts WHERE part='applied_exchanges'",
        0,
    )
    .await;
    assert!(f.requests().is_empty() && f.iris.sent().is_empty());
    f.close().await;
}

async fn legacy_append(f: &Fixture, context: &MessageContext) {
    commit_turn(f, context).await;
    for statement in [
        "DELETE FROM session_turn_applications",
        "UPDATE session_metadata SET turn_count=0, preview=''",
        "INSERT INTO session_context_parts(session_id, part) SELECT session_id, 'applied_exchanges' FROM session_metadata",
        "INSERT INTO session_context_items(session_id, part, item_key) SELECT active_session_id, 'applied_exchanges', canonical_message_id FROM question_reply_outbox",
    ] {
        f.state
            .exec(statement, vec![])
            .await
            .expect("legacy append");
    }
    assert_value(
        f,
        "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges'",
        1,
    )
    .await;
    assert_value(f, "SELECT turn_count FROM session_metadata", 0).await;
}

#[tokio::test]
async fn a_pinned_legacy_append_is_never_repeated_and_its_marker_lives_at_most_as_long_as_the_reply()
 {
    for resume in [true, false] {
        let f = Fixture::start(Setup::default()).await;
        let input = super::message("8220", "!질문 원문");
        let context = pending_answer(&f, &input, true).await;
        f.state
            .exec("UPDATE session_metadata SET pinned=1", vec![])
            .await
            .expect("pin");
        legacy_append(&f, &context).await;
        if resume {
            assert_eq!(super::run(&f, input).await, chatbot_inbox::Outcome::Success);
        } else {
            let before = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
            let pruned = chatbot_quota::usage::prune_replies_before(&f.state.db, before, 1, None)
                .await
                .expect("prune");
            assert_eq!(pruned, 1);
        }
        assert_value(
            &f,
            "SELECT count(*) FROM session_context_items WHERE part='recent'",
            2,
        )
        .await;
        assert_value(
            &f,
            "SELECT turn_count FROM session_metadata",
            i64::from(resume),
        )
        .await;
        assert_value(
            &f,
            "SELECT count(*) FROM session_context_parts WHERE part='applied_exchanges'",
            0,
        )
        .await;
        assert!(f.requests().is_empty() && f.iris.sent().is_empty());
        f.close().await;
    }
}

#[tokio::test]
async fn a_managed_summary_rejection_after_progress_never_advances_or_regenerates() {
    for rejected in [Err(super::super::rejection()), Ok(super::receipt("failed"))] {
        let f = Fixture::start(Setup::default()).await;
        summary_source(&f);
        f.iris
            .0
            .transport
            .script()
            .responses
            .extend([Ok(super::receipt("handoff_completed")), rejected]);
        let (repo, input) = admit(&f, "!요약").await;
        consume(&f, repo).await;
        assert_value(&f, "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='permanent' AND attempts=1", 1).await;
        assert_value(
        &f,
        "SELECT count(*) FROM chat_summary_deliveries WHERE state='rejected' AND target_cursor=42",
        1,
    )
    .await;
        assert_value(&f, "SELECT count(*) FROM chat_summary_cursors", 0).await;
        assert_eq!(f.requests().len(), 1);
        assert_eq!(f.iris.sent().len(), 2);
        assert_eq!(
            super::run(&f, input).await,
            chatbot_inbox::Outcome::Permanent
        );
        assert_eq!(f.requests().len(), 1);
        assert_eq!(f.iris.sent().len(), 2);
        assert_eq!(
            super::run(&f, super::message("79062", "!요약")).await,
            chatbot_inbox::Outcome::Success
        );
        assert_eq!(f.requests().len(), 2);
        assert_eq!(f.iris.sent().len(), 4);
        assert_value(&f, "SELECT last_message_id FROM chat_summary_cursors", 42).await;
        f.close().await;
    }
}

pub(super) fn summary_source(f: &Fixture) {
    let mut item = iris_client::RecentMessage::default();
    item.sequence_id = 42;
    item.user_id = 7;
    item.created_at = time::OffsetDateTime::now_utc().unix_timestamp();
    item.message = "오늘 회의에서 정리한 내용입니다.".to_owned();
    *super::super::fixture::locked(&f.iris.0.recent) = Some(vec![item]);
}

#[derive(Default)]
struct Paused(tokio::sync::Notify);

impl chatbot_provider::ai::Generator for Paused {
    fn generate<'a>(
        &'a self,
        _: &'a chatbot_provider::ai::CompletionRequest,
        _: tokio::time::Instant,
        _: Option<&'a str>,
    ) -> chatbot_provider::ai::Generation<'a> {
        Box::pin(async move {
            self.0.notified().await;
            Ok(chatbot_provider::ai::CompletionResult {
                text: r#"{"response_mode":"answer","answer_body":"오늘 회의 내용입니다."}"#.into(),
                model: "fixture".into(),
                ..chatbot_provider::ai::CompletionResult::default()
            })
        })
    }
}

#[tokio::test]
async fn recovered_generation_cannot_publish_a_summary_or_create_an_answer_session_late() {
    use chatbot_state::storage::webhook_inbox::ExpiredClaims;

    use std::sync::Arc;
    for command in ["!요약", super::QUESTION] {
        let f = Fixture::start(Setup::default()).await;
        summary_source(&f);
        let paused = Arc::new(Paused::default());
        assert!(f.generator.upstream.set(paused.clone()).is_ok());
        let (repo, _) = admit(&f, command).await;
        let worker = consume(&f, repo.clone());
        let reclaim = async {
            f.until(|f| f.requests().len() == 1).await;
            expire_processing(&f).await;
            let expired = ExpiredClaims {
                now: std::time::SystemTime::now(),
                max_attempts: 3,
                limit: 1,
            };
            repo.recover_expired_claims(expired, None)
                .await
                .expect("recover");
            paused.0.notify_one();
        };
        tokio::join!(worker, reclaim);
        assert_value(&f, "SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'", 1).await;
        assert_value(&f, "SELECT count(*) FROM session_metadata", 0).await;
        assert_value(&f, "SELECT count(*) FROM question_reply_outbox", 0).await;
        assert_value(&f, "SELECT count(*) FROM chat_summary_deliveries", 0).await;
        assert_eq!(f.iris.sent().len(), usize::from(command == "!요약"));
        f.close().await;
    }
}

#[tokio::test]
async fn an_exhausted_reissue_is_repaired_from_inbox_proof_before_the_next_summary() {
    use chatbot_features::irisreply::{FailureClass, TransportError};
    let f = Fixture::start(Setup::default()).await;
    summary_source(&f);
    f.state.exec("CREATE TRIGGER fail_negative_receipt BEFORE UPDATE OF state ON chat_summary_deliveries WHEN NEW.state='rejected' BEGIN SELECT RAISE(ABORT,'receipt failed'); END",vec![]).await.expect("fault");
    {
        let mut script = f.iris.0.transport.script();
        script
            .responses
            .push_back(Ok(super::receipt("handoff_completed")));
        script.responses.extend((0..3).map(|_| {
            Err(TransportError::new(
                FailureClass {
                    conflict: Some(iris_client::ReplyConflict::FailedBeforeHandoff),
                    permanent: true,
                    ..FailureClass::default()
                },
                "not handed off",
            ))
        }));
    }
    let (repo, _) = admit(&f, "!요약").await;
    consume(&f, repo).await;
    assert_eq!(f.iris.sent().len(), 4);
    assert_eq!(f.requests().len(), 1);
    assert_value(
        &f,
        "SELECT count(*) FROM chatbot_unrecorded_summary_rejections",
        1,
    )
    .await;
    f.state
        .exec("DROP TRIGGER fail_negative_receipt", vec![])
        .await
        .expect("restored");
    assert_eq!(
        super::run(&f, super::message("79062", "!요약")).await,
        chatbot_inbox::Outcome::Success
    );
    assert_value(
        &f,
        "SELECT count(*) FROM chat_summary_deliveries WHERE state='rejected'",
        1,
    )
    .await;
    assert_value(&f, "SELECT last_message_id FROM chat_summary_cursors", 42).await;
    assert_eq!(f.requests().len(), 2);
    f.close().await;
}

#[tokio::test]
async fn summary_notices_in_message_history_never_release_an_unconfirmed_range() {
    use chatbot_inbox::Outcome;
    let f = Fixture::start(Setup::default()).await;
    summary_source(&f);
    f.state.exec("CREATE TRIGGER reject_summary_receipt BEFORE UPDATE OF state ON chat_summary_deliveries WHEN NEW.state='confirmed' BEGIN SELECT RAISE(ABORT,'fixture'); END",vec![]).await.expect("fault");
    assert_eq!(
        super::run(&f, super::message("79101", "!요약")).await,
        Outcome::Unknown
    );
    f.state
        .exec("DROP TRIGGER reject_summary_receipt", vec![])
        .await
        .expect("reset");
    assert_eq!(
        super::run(&f, super::message("79102", "!요약")).await,
        Outcome::Unknown
    );
    assert_eq!(f.requests().len(), 1);
    let mut replies = f.bodies();
    assert_eq!(replies.len(), 4);
    let catalog = super::super::catalog();
    assert_eq!(replies[3], catalog.get(PENDING_SUMMARY_KEY, &[]));
    replies.push(catalog.get("bot.chat_summary.empty", &[]));
    append_history(&f, replies);
    assert_eq!(
        super::run(&f, super::message("79103", "!요약")).await,
        Outcome::Unknown
    );
    assert_eq!(f.requests().len(), 1);
    assert_value(
        &f,
        "SELECT count(*) FROM chat_summary_deliveries WHERE state='sending' AND target_cursor=42",
        1,
    )
    .await;
    assert_value(&f, "SELECT count(*) FROM chat_summary_cursors", 0).await;
    append_history(&f, ["새로운 일정입니다.".to_owned()]);
    assert_eq!(
        super::run(&f, super::message("79104", "!요약")).await,
        Outcome::Success
    );
    assert_eq!(f.requests().len(), 2);
    assert_value(&f, "SELECT last_message_id FROM chat_summary_cursors", 48).await;
    f.close().await;
}

fn append_history(f: &Fixture, replies: impl IntoIterator<Item = String>) {
    let mut recent = super::super::fixture::locked(&f.iris.0.recent);
    let history = recent.as_mut().expect("conversation");
    let first = history.last().expect("previous").sequence_id + 1;
    for (sequence_id, text) in (first..).zip(replies) {
        let mut item = iris_client::RecentMessage::default();
        item.sequence_id = sequence_id;
        item.user_id = 8;
        item.created_at = time::OffsetDateTime::now_utc().unix_timestamp();
        item.message = text;
        history.push(item);
    }
}
