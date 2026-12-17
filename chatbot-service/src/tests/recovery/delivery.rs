use super::{
    Fixture, Setup, admit, assert_value, consume, pending_answer, receipt, reply_state, scalar,
};
use chatbot_features::irisreply::{ConflictCode, FailureClass, TransportError};
use chatbot_features::types::MessageContext;
use chatbot_features::usage::ReplyState;
use chatbot_state::storage::webhook_inbox::Settlement;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeliveryCase {
    OutcomeUnknown,
    UnknownConflict,
    Permanent,
    Delivered,
    Staged,
    NotSent,
    Unavailable,
}

#[tokio::test]
async fn inbox_preserves_terminal_delivery_failures_and_confirmed_replies() {
    for case in [
        DeliveryCase::OutcomeUnknown,
        DeliveryCase::UnknownConflict,
        DeliveryCase::Permanent,
        DeliveryCase::Delivered,
        DeliveryCase::Staged,
        DeliveryCase::NotSent,
        DeliveryCase::Unavailable,
    ] {
        assert_replayed_delivery(case).await;
    }
}

async fn assert_replayed_delivery(case: DeliveryCase) {
    let f = Fixture::start(Setup::default()).await;
    let context = replay(&f, case).await;
    assert_settled_without_generation(&f).await;
    if let Some(reason) = case.terminal_reason() {
        assert_review(&f, &context, reason).await;
    } else {
        assert_completion(&f, &context, case).await;
    }
    f.close().await;
}

async fn assert_settled_without_generation(f: &Fixture) {
    assert_eq!(f.requests().len(), 0);
    assert_value(
        f,
        "SELECT count(*) FROM iris_webhook_inbox WHERE payload='{}'",
        1,
    )
    .await;
}

impl DeliveryCase {
    const fn terminal_reason(self) -> Option<&'static str> {
        match self {
            Self::OutcomeUnknown | Self::UnknownConflict => Some("outcome_unknown"),
            Self::Permanent => Some("permanent"),
            Self::Delivered | Self::Staged | Self::NotSent | Self::Unavailable => None,
        }
    }
}

fn queue_result(f: &Fixture, case: DeliveryCase) {
    let mut script = f.iris.0.transport.script();
    let result = match case {
        DeliveryCase::OutcomeUnknown => Ok(receipt("outcome_unknown")),
        DeliveryCase::UnknownConflict => Err(TransportError::new(
            FailureClass {
                conflict: Some(ConflictCode::OutcomeUnknown),
                permanent: true,
                ..FailureClass::default()
            },
            ConflictCode::OutcomeUnknown.as_str(),
        )),
        DeliveryCase::Permanent => Err(super::super::rejection()),
        DeliveryCase::NotSent => Ok(receipt("failed")),
        DeliveryCase::Unavailable => Err(super::super::commands::not_sent()),
        DeliveryCase::Staged | DeliveryCase::Delivered => return,
    };
    script.responses.push_back(result);
}

async fn assert_review(f: &Fixture, context: &MessageContext, reason: &str) {
    assert_eq!(reply_state(f, context).await, ReplyState::Staged);
    assert_eq!(f.iris.sent().len(), 1);
    let actual = f
        .state
        .db
        .read(|conn| {
            let sql = "SELECT terminal_reason FROM iris_webhook_inbox WHERE status='manual_review'";
            Ok::<_, sqlitedb::Error>(conn.query_row(sql, [], |row| row.get::<_, String>(0))?)
        })
        .await
        .expect("review");
    assert_eq!(actual, reason);
    assert_value(f, "SELECT attempts FROM iris_webhook_inbox", 2).await;
}

async fn assert_completion(f: &Fixture, context: &MessageContext, case: DeliveryCase) {
    assert_eq!(reply_state(f, context).await, ReplyState::Finalized);
    assert_sends(f, case);
    let attempts = scalar(f, "SELECT attempts FROM iris_webhook_inbox").await;
    assert_eq!(
        attempts,
        2 + i64::from(case == DeliveryCase::NotSent),
        "{case:?}"
    );
    assert_value(
        f,
        "SELECT count(*) FROM iris_webhook_inbox WHERE status='completed'",
        1,
    )
    .await;
}

#[tokio::test]
async fn a_confirmed_mention_is_not_sent_again_when_file_admission_fails() {
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, super::QUESTION).await;
    let context = pending_answer(&f, &incoming, false).await;
    f.state.exec(
        "UPDATE question_reply_outbox SET artifact_format='txt',artifact_file_name='answer.txt',artifact_content_type='text/plain',artifact_content=x'61'",
        vec![],
    ).await.expect("file");
    f.iris
        .0
        .transport
        .script()
        .responses
        .extend([Ok(receipt("handoff_completed")), Ok(receipt("failed"))]);
    consume(&f, repo).await;
    let sent = f.iris.sent();
    assert_eq!(
        sent.iter().map(|item| item.kind).collect::<Vec<_>>(),
        ["message", "file"]
    );
    assert_eq!(sent[0].mentions, 1);
    assert_eq!(reply_state(&f, &context).await, ReplyState::Staged);
    assert_value(&f,"SELECT attempts FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'",1).await;
    f.close().await;
}

async fn replay(f: &Fixture, case: DeliveryCase) -> MessageContext {
    let (repo, incoming) = admit(f, super::QUESTION).await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let context = pending_answer(f, &incoming, case == DeliveryCase::Delivered).await;
    let retry = Settlement::Retry {
        detail: "failed",
        available_at: SystemTime::now(),
        max_attempts: 6,
        terminal: None,
    };
    repo.settle(&item, retry, None).await.expect("requeue");
    queue_result(f, case);
    consume(f, repo).await;
    context
}

fn assert_sends(f: &Fixture, case: DeliveryCase) {
    let sent = f.iris.sent();
    if matches!(case, DeliveryCase::NotSent | DeliveryCase::Unavailable) {
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].request_id, sent[1].request_id);
    } else {
        assert_eq!(sent.len(), usize::from(case == DeliveryCase::Staged));
    }
}

#[tokio::test]
async fn image_failures_and_cancellation_survive_a_successful_profile_notice() {
    for case in [
        DeliveryCase::OutcomeUnknown,
        DeliveryCase::Permanent,
        DeliveryCase::Unavailable,
    ] {
        assert_profile_failure(case).await;
    }
}

async fn assert_profile_failure(case: DeliveryCase) {
    use chatbot_features::irisreply::image_reply_command;
    use chatbot_features::profile::Runtime;
    use chatbot_features::types::{PolicyReplier, ReplyPolicy};
    use chatbot_state::inbox::{Outcome, Processing};

    use crate::scope::Attribution;
    let f = Fixture::start(Setup::default()).await;
    let context = MessageContext::from_incoming(&super::message("79089", "!프사"));
    let command = image_reply_command(&context, vec![0x7f; 20].into(), "image/png".into());
    let cancel = case == DeliveryCase::Unavailable;
    if cancel {
        f.iris.0.transport.script().hang = true;
    } else {
        queue_result(&f, case);
    }
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(async {
            let handle = &f.service.handle;
            let image = handle.send_profile_image(&context, command);
            if cancel {
                cancel_image(image).await;
                f.iris.0.transport.script().hang = false;
            } else {
                assert_ne!(image.await, Outcome::Success);
            }
            assert!(
                handle
                    .send_reply_with_policy(
                        &context,
                        "전송 안내",
                        ReplyPolicy::new("notice_failed")
                    )
                    .await
            );
        })
        .await;
    let expected = expected_profile_failure(case);
    assert_eq!(processing.settled().await, expected);
    assert_eq!(f.iris.sent().len(), 2);
    f.close().await;
}

async fn cancel_image(image: impl Future<Output = chatbot_state::inbox::Outcome>) {
    tokio::select! {
        biased;
        _ = image => panic!("image should remain in flight"),
        () = std::future::ready(()) => {}
    }
}

fn expected_profile_failure(case: DeliveryCase) -> chatbot_state::inbox::Outcome {
    if case == DeliveryCase::Permanent {
        chatbot_state::inbox::Outcome::Permanent
    } else {
        chatbot_state::inbox::Outcome::Unknown
    }
}

#[tokio::test]
async fn confirmed_profile_with_a_failed_receipt_is_unknown_and_not_sent_again() {
    use chatbot_features::irisreply::image_reply_command;
    use chatbot_features::profile::Runtime;
    use chatbot_state::inbox::{Outcome, Processing};

    use crate::scope::Attribution;
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!프사").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut context = MessageContext::from_incoming(&incoming);
    context.inbox_claim = Some(repo.effect_claim(&item));
    f.state.exec("CREATE TRIGGER fail_image_receipt BEFORE UPDATE OF command_effect ON chatbot_webhook_inbox_metadata WHEN NEW.command_effect='image_delivered' BEGIN SELECT RAISE(ABORT,'fixture'); END",vec![]).await.expect("fault");
    let command = image_reply_command(&context, vec![1; 32].into(), "image/png".to_owned());
    let processing = Processing::default();
    let result = Attribution::Message(processing.clone())
        .scope(f.service.handle.send_profile_image(&context, command))
        .await;
    assert_eq!(result, Outcome::Unknown);
    assert_eq!(processing.settled().await, Outcome::Unknown);
    super::expire_processing(&f).await;
    consume(&f, repo).await;
    assert_eq!(f.iris.sent().len(), 1);
    assert_value(
        &f,
        "SELECT count(*) FROM iris_webhook_inbox WHERE terminal_reason='outcome_unknown'",
        1,
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn an_image_canceled_before_writer_admission_is_not_an_unknown_handoff() {
    use chatbot_features::irisreply::image_reply_command;
    use chatbot_features::profile::Runtime;
    use chatbot_state::inbox::{Outcome, Processing};

    use crate::scope::Attribution;
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!프사").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut context = MessageContext::from_incoming(&incoming);
    context.inbox_claim = Some(repo.effect_claim(&item));
    let command = image_reply_command(&context, vec![1; 32].into(), "image/png".to_owned());
    let processing = Processing::default();
    let release = f.state.hold_writer().await;
    Attribution::Message(processing.clone())
        .scope(cancel_image(
            f.service.handle.send_profile_image(&context, command),
        ))
        .await;
    release.send(()).expect("release writer");
    processing.report(Outcome::Canceled);
    assert_eq!(f.iris.sent().len(), 0);
    assert_value(
        &f,
        "SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect IS NOT NULL",
        0,
    )
    .await;
    let outcome = processing.settled().await;
    assert_eq!(outcome, Outcome::Canceled);
    let retry = Settlement::Retry {
        detail: outcome.as_str(),
        available_at: SystemTime::now(),
        max_attempts: 3,
        terminal: outcome.dead_reason(),
    };
    assert_eq!(
        repo.settle(&item, retry, None).await.expect("settle"),
        chatbot_state::storage::webhook_inbox::Transition::Retry
    );
    f.close().await;
}

#[tokio::test]
async fn a_stock_card_becomes_uncertain_only_after_the_image_marker() {
    use chatbot_features::types::JobOutcome;
    use chatbot_state::inbox::Outcome;

    use crate::command::{CommandStage, Settlement as JobSettlement};
    use crate::commands::stock::StockJob;
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!주식 삼성전자").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut context = MessageContext::from_incoming(&incoming);
    context.inbox_claim = Some(repo.effect_claim(&item));
    let job = StockJob {
        replies: &f.service.handle.replies,
        cards: &super::super::fixture::Unused,
    };
    let early = CommandStage::default();
    let release = f.state.hold_writer().await;
    cancel_image(job.run(&context, "삼성전자", &early)).await;
    release.send(()).expect("release writer");
    assert_eq!(
        early.settle(JobOutcome::Timeout),
        JobSettlement::FailedBeforeWork
    );
    assert_eq!(f.iris.sent().len(), 0);
    f.iris.0.transport.script().hang = true;
    let late = CommandStage::default();
    tokio::select! {
        _ = job.run(&context, "삼성전자", &late) => panic!("Iris is blocked"),
        () = f.until(|fixture| !fixture.iris.sent().is_empty()) => {}
    }
    assert_eq!(
        late.settle(JobOutcome::Timeout),
        JobSettlement::Settled(Outcome::Unknown)
    );
    assert_value(
        &f,
        "SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect='image'",
        1,
    )
    .await;
    f.close().await;
}
