use std::time::Duration;

use super::{Fixture, ROOM, Setup, USER, assert_value, message, pending_answer, reply_state, run};
use crate::bot::service::tests::fixture::photo;
use crate::bot::service::userlock::owner_lock_key;
use crate::bot::types::{LockScope, MessageContext};
use crate::bot::usage::ReplyState;
use crate::inbox::Outcome;

#[tokio::test]
async fn pending_answer_waits_for_owner_without_busy_reply_or_regeneration() {
    for (delivered, thread) in [(false, false), (true, false), (false, true), (true, true)] {
        let f = Fixture::start(Setup::default()).await;
        let mut incoming = message("79001", "!질문 이전 응답");
        if thread {
            incoming.thread_id = "789990".into();
            incoming.attachment =
                r#"{"src_type":"1","srcLogId":"789990","src_message":"기존 원문"}"#.into();
            incoming.thread_scope = 2;
        }
        let context = pending_answer(&f, &incoming, delivered).await;
        let key = owner_lock_key(ROOM, USER, LockScope::Ask).expect("key");
        let guard = f
            .service
            .handle
            .locker
            .acquire(&key, Duration::ZERO)
            .expect("fixture")
            .expect("fixture");
        let result = run(&f, incoming.clone()).await;
        assert_reset_blocked(&f, &context).await;
        let expected = if delivered {
            ReplyState::Delivered
        } else {
            ReplyState::Staged
        };
        assert_eq!(reply_state(&f, &context).await, expected);
        assert_eq!(result, Outcome::Failed);
        assert_eq!(f.requests().len(), 0);
        assert_eq!(f.bodies().len(), 0);
        drop(guard);
        let control = run(&f, incoming).await;
        assert_eq!(control, Outcome::Success);
        assert_eq!(f.iris.sent().len(), usize::from(!delivered));
        assert_eq!(reply_state(&f, &context).await, ReplyState::Finalized);
        assert_eq!(f.requests().len(), 0);
        f.close().await;
    }
}

async fn assert_reset_blocked(f: &Fixture, context: &MessageContext) {
    let sid = context.active_session_id.clone();
    let reset = f
        .state
        .db
        .write(sqlitedb::WriteOptions::default(), move |tx| {
            crate::session::reset_session_memory(tx, &sid)
        })
        .await;
    assert!(matches!(
        reset,
        Err(sqlitedb::WriteError::Aborted(
            crate::session::SessionError::RepliesPending
        ))
    ));
}

#[tokio::test]
async fn image_download_failure_preserves_the_full_catalog_and_every_prior_turn() {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 20;
    let f = Fixture::start(setup).await;
    for id in 81000..81020 {
        assert_eq!(
            run(&f, message(&id.to_string(), "!질문 기존 대화입니다")).await,
            Outcome::Success
        );
    }
    f.iris
        .0
        .fail_chunks
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        run(&f, photo("79012", "!질문 사진 설명")).await,
        Outcome::Success
    );
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE turn_count=1",
        20,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE turn_count=0",
        0,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_items WHERE part='recent'",
        40,
    )
    .await;
    assert_value(&f, "SELECT count(*) FROM question_reply_outbox WHERE canonical_message_id='canonical-79012' AND reply_kind='notice' AND state='finalized'", 1).await;
    assert_value(&f, "SELECT count(*) FROM session_deletion_tombstones", 0).await;
    assert_eq!(f.requests().len(), 20);
    f.close().await;
}

#[tokio::test]
async fn command_lane_rejection_preserves_the_old_session() {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 1;
    let f = Fixture::start(setup).await;
    assert_eq!(
        run(&f, message("79051", "!질문 앞 대화")).await,
        Outcome::Success
    );
    f.service
        .handle
        .pools
        .for_kind(crate::bot::service::jobs::ASK)
        .shut();
    run(&f, message("79052", "!질문 다음 대화")).await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='790510' AND turn_count=1",
        1,
    )
    .await;
    assert_value(&f, "SELECT count(*) FROM session_metadata", 1).await;
    assert_eq!(f.requests().len(), 1);
    f.close().await;
}
