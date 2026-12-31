use chatbot_commands::answer::{Outgoing, Runtime};
use chatbot_features::irisreply::{FailureClass, TransportError, Unconfirmed};
use chatbot_quota::usage::{Content, StoredReply};
use std::assert_matches;

use super::{
    Fixture, MessageContext, QUESTION, ReplyState, Setup, admit, assert_value, consume,
    expire_processing, pending_answer, receipts::summary_source, reply_state,
};
use crate::runtime::QuestionSettlement;

async fn answer(f: &Fixture, delivered: bool) -> MessageContext {
    let (repo, incoming) = admit(f, QUESTION).await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut context = pending_answer(f, &incoming, delivered).await;
    context.inbox_claim = Some(repo.effect_claim(&item));
    context
}

async fn stored(f: &Fixture, context: &MessageContext) -> StoredReply {
    f.service
        .handle
        .usage
        .load_reply(&context.canonical_message_id)
        .await
        .expect("read")
        .expect("stored")
}

#[tokio::test]
async fn a_replaced_worker_cannot_commit_delivery_charge_clear_or_block() {
    for settlement in [
        QuestionSettlement::Delivered,
        QuestionSettlement::Blocked,
        QuestionSettlement::Cleared,
    ] {
        let f = Fixture::start(Setup::default()).await;
        let delivered = settlement == QuestionSettlement::Cleared;
        let meta = answer(&f, delivered).await;
        let original = reply_state(&f, &meta).await;
        let pending = "SELECT count(*) FROM ai_usage_ledger WHERE state='pending'";
        assert_value(&f, pending, i64::from(!delivered)).await;
        f.state
            .exec(
                "UPDATE iris_webhook_inbox SET claim_token='replacement'",
                vec![],
            )
            .await
            .expect("replace owner");
        assert!(
            !f.service.handle.settle_question(&meta, settlement).await,
            "{settlement:?}"
        );
        assert_eq!(reply_state(&f, &meta).await, original);
        assert_value(&f, pending, i64::from(!delivered)).await;
        f.close().await;
    }
}

#[tokio::test]
async fn a_lease_that_expires_while_settlement_is_queued_cannot_commit() {
    let f = Fixture::start(Setup::default()).await;
    let meta = answer(&f, false).await;
    let db = std::sync::Arc::clone(&f.state.db);
    let (release, wait) = std::sync::mpsc::channel();
    let (started, held) = tokio::sync::oneshot::channel();
    let expiry = tokio::spawn(async move {
        db.write(sqlitedb::WriteOptions::default(), move |tx| {
            started.send(()).expect("notify writer ready");
            wait.recv().expect("release writer");
            tx.execute(
                "UPDATE iris_webhook_inbox SET lease_until=lease_until-1925000",
                [],
            )
        })
        .await
        .expect("expire")
    });
    held.await.expect("writer ready");
    {
        let questions = &f.service.handle.questions;
        let result = questions.settle(
            (&meta).into(),
            QuestionSettlement::Delivered,
            questions.write_deadline(),
        );
        tokio::pin!(result);
        tokio::select! {
            biased;
            _ = &mut result => panic!("writer should be occupied"),
            () = std::future::ready(()) => {}
        }
        release.send(()).expect("release writer");
        assert_eq!(expiry.await.expect("writer"), 1);
        assert!(result.await.is_err());
    }
    assert_eq!(reply_state(&f, &meta).await, ReplyState::Staged);
    assert_value(
        &f,
        "SELECT count(*) FROM ai_usage_ledger WHERE state='pending'",
        1,
    )
    .await;
    f.close().await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handoff {
    Part,
    File,
    Mention,
    Reissue,
}

async fn prepare_handoff(f: &Fixture, meta: &MessageContext, handoff: Handoff) -> StoredReply {
    if matches!(handoff, Handoff::File | Handoff::Mention) {
        f.state.exec(
                "UPDATE question_reply_outbox SET artifact_format='txt',artifact_file_name='answer.txt',artifact_content_type='text/plain',artifact_content=x'61'",
                vec![],
            ).await.expect("file");
    }
    let mut reply = stored(f, meta).await;
    if handoff == Handoff::Part {
        reply.reply.reply_text = format!("{}\n{}", "가".repeat(7000), "나".repeat(7000));
    } else if handoff == Handoff::Reissue {
        reject_before_handoff(f);
    }
    reply
}

#[tokio::test]
async fn an_expired_claim_blocks_every_followup_handoff_including_iris_reissue() {
    for handoff in [
        Handoff::Part,
        Handoff::File,
        Handoff::Mention,
        Handoff::Reissue,
    ] {
        let f = Fixture::start(Setup::default()).await;
        let meta = answer(&f, false).await;
        let reply = prepare_handoff(&f, &meta, handoff).await;
        let outgoing = Outgoing {
            reply: &reply,
            mention: handoff == Handoff::Mention,
            latency: None,
        };
        let first = f.iris.0.transport.pause_send(1);
        let revoke = async {
            f.until(|f| !f.iris.sent().is_empty()).await;
            expire_processing(&f).await;
            first.send(()).expect("resume send");
        };
        let (result, ()) = tokio::join!(f.service.handle.send_answer(&meta, outgoing), revoke);
        let sent = f.iris.sent();
        assert_eq!(sent.len(), 1, "{handoff:?}");
        assert_eq!(
            sent[0].kind,
            if handoff == Handoff::File {
                "file"
            } else {
                "message"
            }
        );
        assert_eq!(sent[0].mentions, usize::from(handoff == Handoff::Mention));
        let expected = if handoff == Handoff::Reissue {
            Unconfirmed::NotSent
        } else {
            Unconfirmed::Unknown
        };
        assert_eq!(result, Err(expected), "{handoff:?}");
        f.close().await;
    }
}

#[tokio::test]
async fn a_staged_notice_cannot_be_sent_for_another_claim_or_after_expiry() {
    let f = Fixture::start(Setup::default()).await;
    let context = answer(&f, false).await;
    let mut reply = stored(&f, &context).await;
    reply.reply.content = Content::Notice;
    for expired in [false, true] {
        if expired {
            reply
                .reply
                .canonical_message_id
                .clone_from(&context.canonical_message_id);
            expire_processing(&f).await;
        } else {
            reply.reply.canonical_message_id = "message:another".into();
        }
        let outgoing = Outgoing {
            reply: &reply,
            mention: false,
            latency: None,
        };
        assert_eq!(
            f.service.handle.send_answer(&context, outgoing).await,
            Err(Unconfirmed::NotSent)
        );
    }
    assert_eq!(f.iris.sent().len(), 0);
    f.close().await;
}

#[tokio::test]
async fn a_summary_sent_across_recovery_cannot_late_commit_its_receipt_or_cursor() {
    let f = Fixture::start(Setup::default()).await;
    summary_source(&f);
    let (repo, _) = admit(&f, "!요약").await;
    let resume = f.iris.0.transport.pause_send(2);
    let revoke = async {
        f.until(|f| f.iris.sent().len() == 2).await;
        expire_processing(&f).await;
        repo.recover_expired_claims(
            chatbot_state::storage::webhook_inbox::ExpiredClaims {
                now: std::time::SystemTime::now(),
                max_attempts: 3,
                limit: 1,
            },
            None,
        )
        .await
        .expect("recovery");
        resume.send(()).expect("resume summary");
    };
    tokio::join!(consume(&f, repo.clone()), revoke);
    assert_value(&f, "SELECT count(*) FROM chat_summary_cursors", 0).await;
    assert_value(
        &f,
        "SELECT count(*) FROM chat_summary_deliveries WHERE state='sending'",
        1,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM iris_webhook_inbox WHERE terminal_reason='outcome_unknown'",
        1,
    )
    .await;
    assert_eq!(f.iris.sent().len(), 2);
    f.close().await;
}

#[tokio::test]
async fn a_replaced_owner_cannot_append_a_delivered_turn() {
    let f = Fixture::start(Setup::default()).await;
    let meta = answer(&f, true).await;
    let reply = stored(&f, &meta).await;
    f.state
        .exec(
            "UPDATE iris_webhook_inbox SET claim_token='replacement'",
            vec![],
        )
        .await
        .expect("rotate");
    let question = chatbot_commands::answer::Question {
        context: &meta,
        prompt: "원문",
        kind: chatbot_emoticon::parse::CommandKind::Ask,
    };
    f.service
        .controllers
        .generation
        .answer
        .resume(question, &reply)
        .await;
    assert_value(&f, "SELECT turn_count FROM session_metadata", 0).await;
    assert_eq!(reply_state(&f, &meta).await, ReplyState::Delivered);
    assert_eq!(f.iris.sent().len(), 0);
    f.close().await;
}

#[tokio::test]
async fn an_expired_emoticon_owner_cannot_replace_or_release_prepared_bytes() {
    use chatbot_emoticon::fixture::{sample_pack, sync_fixture_pack};
    use chatbot_emoticon::{DeliverySettlement, Settings, Store, StoredDelivery};
    let f = Fixture::start(Setup::default()).await;
    sync_fixture_pack(&f.state.db, &sample_pack()).await;
    let store = Store::new(
        std::sync::Arc::clone(&f.state.db),
        Settings::default(),
        None,
    )
    .with_picker(|_| 0);
    let (repo, incoming) = admit(&f, "!팩콘 썰스").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut meta = MessageContext::from_incoming(&incoming);
    meta.inbox_claim = Some(repo.effect_claim(&item));
    let selection = store.prepare("packcon", "썰스").await.expect("prepare");
    let image = store
        .select(&selection, &meta.room_id)
        .await
        .expect("image");
    let original = store
        .prepare_delivery(&meta, &image)
        .await
        .expect("persist");
    assert_matches!(original, StoredDelivery::Prepared(_));
    expire_processing(&f).await;
    assert!(
        store
            .settle_delivery(&meta, DeliverySettlement::Unknown)
            .await
            .is_err()
    );
    assert_eq!(
        store.load_delivery(&meta).await.expect("read"),
        Some(original)
    );
    assert!(store.prepare_delivery(&meta, &image).await.is_err());
    f.close().await;
}

#[tokio::test]
async fn the_identity_check_precedes_an_artifact_mention() {
    let f = Fixture::start(Setup::default()).await;
    let meta = answer(&f, false).await;
    f.state.exec(
        "UPDATE question_reply_outbox SET artifact_format='txt',artifact_file_name='answer.txt',artifact_content_type='text/plain',artifact_content=x'61'",
        vec![],
    ).await.expect("file");
    let mut reply = stored(&f, &meta).await;
    reply.reply.canonical_message_id = "message:unrelated".into();
    let outgoing = Outgoing {
        reply: &reply,
        mention: true,
        latency: None,
    };
    let result = f.service.handle.send_answer(&meta, outgoing).await;
    assert_eq!(f.iris.sent().len(), 0);
    assert_eq!(result, Err(Unconfirmed::NotSent));
    f.close().await;
}

#[tokio::test]
async fn canceled_claim_validation_does_not_mark_an_unattempted_reply_unknown() {
    use chatbot_features::types::{Handoff, HandoffGuard, ReplyCommand};
    use chatbot_inbox::{Outcome, Processing};

    use crate::scope::Attribution;
    struct Waiting;
    impl HandoffGuard for Waiting {
        fn permits(&self) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }
    let f = Fixture::start(Setup::default()).await;
    let processing = Processing::default();
    let command = ReplyCommand {
        room_id: "room".into(),
        client_request_id: "chatbotrs:waiting".into(),
        message: "전송 시험".into(),
        ..ReplyCommand::default()
    };
    let handoff = Handoff {
        command: &command,
        guard: Some(&Waiting),
    };
    Attribution::Message(processing.clone()).scope(async{
        tokio::select!{
            biased;
            _ = f.service.handle.replies.send_command(handoff) => panic!("validation should be pending"),
            () = std::future::ready(()) => {}
        }
    }).await;
    processing.report(Outcome::Canceled);
    assert_eq!(f.iris.sent().len(), 0);
    assert_eq!(processing.settled().await, Outcome::Canceled);
    f.close().await;
}

async fn interrupt_after_confirmation(write: impl Future<Output = bool>) {
    tokio::select! {
        biased;
        _=write=>panic!("writer is held"),
        ()=std::future::ready(())=>{}
    }
}

#[tokio::test]
async fn message_settlement_waits_for_the_receipt_of_an_interrupted_send() {
    use chatbot_inbox::{Outcome, Processing};

    use crate::scope::Attribution;
    let f = Fixture::start(Setup::default()).await;
    let meta = answer(&f, false).await;
    let release = f.state.hold_writer().await;
    let processing = Processing::default();
    let handler = &f.service.handle;
    Attribution::Message(processing.clone())
        .scope(interrupt_after_confirmation(
            handler.settle_question(&meta, QuestionSettlement::Delivered),
        ))
        .await;
    let result = processing.settled();
    tokio::pin!(result);
    tokio::select! {
        biased;
        _=&mut result=>panic!("inbox can release the claim before the receipt"),
        ()=std::future::ready(())=>{}
    }
    release.send(()).expect("release");
    assert_eq!(result.await, Outcome::Success);
    assert_eq!(reply_state(&f, &meta).await, ReplyState::Delivered);
    assert_value(
        &f,
        "SELECT count(*) FROM ai_usage_ledger WHERE state='delivered'",
        1,
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn a_child_cannot_finalize_after_cancellation_until_its_owned_write_finishes() {
    use crate::jobs::ASK;
    use chatbot_features::types::ChildJob;
    use chatbot_inbox::{Outcome, Processing};
    use std::time::Duration;
    let f = Fixture::start(Setup::default()).await;
    let meta = answer(&f, false).await;
    let release = f.state.hold_writer().await;
    let processing = Processing::default();
    let handle = f.service.handle.clone();
    let inspect = handle.usage.clone();
    let (dropped, inflight) = tokio::sync::oneshot::channel();
    let job = ChildJob {
        kind: ASK,
        timeout: Duration::from_secs(10),
        max_queue_age: Duration::from_secs(10),
        paid_work: None,
        run: Box::new(move |ctx| {
            Box::pin(async move {
                interrupt_after_confirmation(
                    handle.settle_question(&ctx, QuestionSettlement::Delivered),
                )
                .await;
                dropped.send(()).expect("notify");
            })
        }),
        settle: Box::new(move |ctx, _| Box::pin(confirmed_state(inspect, ctx))),
    };
    let lane = f.service.handle.pools.for_kind(ASK);
    assert!(lane.submit(&processing, &meta, job).await);
    inflight.await.expect("interrupted");
    let result = processing.settled();
    tokio::pin!(result);
    let early = tokio::time::timeout(Duration::from_millis(50), &mut result).await;
    release.send(()).expect("release");
    assert!(early.is_err(), "premature finalization: {early:?}");
    assert_eq!(result.await, Outcome::Success);
    assert_eq!(reply_state(&f, &meta).await, ReplyState::Delivered);
    f.close().await;
}

async fn confirmed_state(
    repo: chatbot_quota::usage::Repository,
    ctx: MessageContext,
) -> chatbot_inbox::Outcome {
    use chatbot_inbox::Outcome;
    let row = repo
        .load_reply(&ctx.canonical_message_id)
        .await
        .expect("lookup")
        .expect("staged");
    if row.state == ReplyState::Delivered {
        Outcome::Success
    } else {
        Outcome::Unknown
    }
}

fn reject_before_handoff(f: &Fixture) {
    f.iris
        .0
        .transport
        .script()
        .responses
        .push_back(Err(TransportError::new(
            FailureClass {
                conflict: Some(iris_client::ReplyConflict::FailedBeforeHandoff),
                permanent: true,
                ..FailureClass::default()
            },
            "reissue",
        )));
}

#[tokio::test]
async fn a_committed_image_marker_cannot_authorize_reissue_after_replacement() {
    use chatbot_inbox::Outcome;
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!도움말").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut meta = MessageContext::from_incoming(&incoming);
    meta.inbox_claim = Some(repo.effect_claim(&item));
    let command = command_image(&meta);
    reject_before_handoff(&f);
    let first = f.iris.0.transport.pause_send(1);
    let replace = async {
        f.until(|f| !f.iris.sent().is_empty()).await;
        f.state
            .exec(
                "UPDATE iris_webhook_inbox SET claim_token='replacement'",
                vec![],
            )
            .await
            .expect("replace");
        first.send(()).expect("resume");
    };
    let (outcome, ()) = tokio::join!(
        f.service.handle.replies.send_command_image(&meta, &command),
        replace
    );
    assert_eq!(f.iris.sent().len(), 1);
    assert_eq!(outcome, Outcome::Unknown);
    assert_value(
        &f,
        "SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect='image'",
        1,
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn a_draw_mention_requires_the_draw_lease_even_while_the_inbox_is_live() {
    use chatbot_draw::Runtime as _;
    use chatbot_features::types::HandoffGuard;
    struct Expired;
    impl HandoffGuard for Expired {
        fn permits(&self) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(std::future::ready(false))
        }
    }
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!그림").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut meta = MessageContext::from_incoming(&incoming);
    meta.inbox_claim = Some(repo.effect_claim(&item));
    f.service.handle.send_guarded_mention(&meta, &Expired).await;
    assert_eq!(f.iris.sent().len(), 0);
    f.service.handle.send_guarded_mention(&meta, &meta).await;
    assert_eq!(f.iris.sent().len(), 1);
    assert_eq!(f.iris.sent()[0].mentions, 1);
    f.close().await;
}

fn command_image(meta: &MessageContext) -> chatbot_features::types::ImageReplyCommand {
    chatbot_features::types::ImageReplyCommand {
        room_id: meta.room_id.clone(),
        image_data: b"png".to_vec().into(),
        mime_type: "image/png".into(),
        client_request_id: "chatbotrs:img:0001".into(),
        thread_id: String::new(),
    }
}

#[tokio::test]
async fn a_replaced_claim_after_the_image_marker_cannot_start_transport() {
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = admit(&f, "!도움말").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut meta = MessageContext::from_incoming(&incoming);
    meta.inbox_claim = Some(repo.effect_claim(&item));
    f.state.exec("CREATE TRIGGER replace_after_marker AFTER UPDATE OF command_effect ON chatbot_webhook_inbox_metadata WHEN NEW.command_effect='image' BEGIN UPDATE iris_webhook_inbox SET claim_token='replacement' WHERE id=NEW.inbox_id; END",vec![]).await.expect("install");
    let outcome = f
        .service
        .handle
        .replies
        .send_command_image(&meta, &command_image(&meta))
        .await;
    assert_eq!(f.iris.sent().len(), 0);
    assert_eq!(outcome, chatbot_inbox::Outcome::Unknown);
    assert_value(
        &f,
        "SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect='image'",
        1,
    )
    .await;
    f.close().await;
}
