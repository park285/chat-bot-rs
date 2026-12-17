use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_features::draw::Runtime;
use chatbot_features::quota::{DrawOutcome, DrawRequest, Enforcer};
use chatbot_features::types::MessageContext;
use chatbot_state::inbox::Outcome;

use super::{Fixture, ROOM, Setup, USER, assert_value, message, run};

fn draw_turn(
    context: &MessageContext,
    operation: &chatbot_features::quota::DrawOperation,
    answer: &str,
) -> chatbot_features::draw::DrawTurn {
    chatbot_features::draw::DrawTurn {
        context: context.clone(),
        operation: operation.clone(),
        prompt: "풍경".to_owned(),
        answer: answer.to_owned(),
    }
}

#[tokio::test]
async fn released_draw_reuses_its_selection_and_only_the_current_claim_can_publish() {
    let f = Fixture::start(Setup::default()).await;
    let handle = &f.service.handle;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let incoming = MessageContext::from_incoming(&message("87301", "!그림 풍경"));
    let context = handle.plan_draw(&incoming).await.expect("plan");
    let request = DrawRequest::new(&context, false, Duration::from_secs(600));
    let first = quota.reserve_draw(request, None).await.expect("reserve");
    quota
        .finish_draw(&first, DrawOutcome::Released, None)
        .await
        .expect("release");
    assert_value(&f, "SELECT count(*) FROM session_metadata", 0).await;
    let retry = handle.plan_draw(&incoming).await.expect("retry");
    assert_eq!(context.active_session_id, retry.active_session_id);
    let request = DrawRequest::new(&retry, false, Duration::from_secs(600));
    let second = quota.reserve_draw(request, None).await.expect("reclaim");
    quota.start_draw(&second, None).await.expect("start");
    assert!(
        !handle
            .finalize_draw(draw_turn(&context, &first, "만들었습니다"))
            .await
    );
    assert_value(&f, "SELECT count(*) FROM session_metadata", 0).await;
    assert!(
        handle
            .finalize_draw(draw_turn(&retry, &second, "만들었습니다"))
            .await
    );
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE turn_count=1",
        1,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_items WHERE part='recent'",
        2,
    )
    .await;
    quota
        .finish_draw(&second, DrawOutcome::HandoffCompleted, None)
        .await
        .expect("settle");
    f.close().await;
}

#[tokio::test]
async fn pinned_draw_session_keeps_no_unbounded_exchange_markers() {
    let f = Fixture::start(Setup::default()).await;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 20);
    let sid = record_pinned(&f, &quota, 87310).await;
    let catalog =
        chatbot_state::session::Catalog::new(Arc::clone(&f.state.db), Duration::from_hours(1));
    catalog.pin_session(&sid, None).await.expect("pin");
    for id in 87311..87322 {
        assert_eq!(record_pinned(&f, &quota, id).await, sid);
    }
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE turn_count=12",
        1,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_items WHERE part='recent'",
        24,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges'",
        0,
    )
    .await;
    assert_eq!(
        chatbot_state::session::prune_turn_applications_before(
            &f.state.db,
            SystemTime::now() + Duration::from_secs(5),
            100,
            None
        )
        .await
        .expect("prune"),
        12
    );
    assert_value(
        &f,
        "SELECT count(*) FROM session_context_parts WHERE part='applied_exchanges'",
        0,
    )
    .await;
    f.close().await;
}

async fn record_pinned(f: &Fixture, quota: &Enforcer, id: i32) -> String {
    let handle = &f.service.handle;
    let incoming = MessageContext::from_incoming(&message(&id.to_string(), "!그림 풍경"));
    let context = handle.plan_draw(&incoming).await.expect("plan");
    let request = DrawRequest::new(&context, false, Duration::from_secs(600));
    let operation = quota.reserve_draw(request, None).await.expect("reserve");
    quota.start_draw(&operation, None).await.expect("start");
    for _ in 0..2 {
        assert!(
            handle
                .finalize_draw(draw_turn(&context, &operation, "만들었습니다"))
                .await
        );
    }
    quota
        .finish_draw(&operation, DrawOutcome::HandoffCompleted, None)
        .await
        .expect("settle");
    context.active_session_id
}

#[tokio::test]
async fn a_delivered_draw_keeps_its_reserved_turn_without_reactivating_an_older_session() {
    use chatbot_state::session::{Catalog, SessionOwner};

    for (existing, threaded) in [(false, false), (true, false), (true, true)] {
        let f = Fixture::start(Setup::default()).await;
        let handle = &f.service.handle;
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        if existing {
            assert_eq!(
                run(&f, message("8811", "!질문 첫 답변")).await,
                Outcome::Success
            );
        }
        let context = plan_reserved(&f, existing, threaded).await;
        let request = DrawRequest::new(&context, false, Duration::from_secs(600));
        let operation = quota.reserve_draw(request, None).await.expect("reserve");
        quota.start_draw(&operation, None).await.expect("start");
        assert_eq!(
            run(&f, message("8813", "!질문 새 답변")).await,
            Outcome::Success
        );
        let catalog = Catalog::new(Arc::clone(&f.state.db), Duration::from_hours(1));
        let owner = SessionOwner::new(ROOM, USER);
        let selected = catalog
            .get_active_session(owner)
            .await
            .expect("lookup")
            .expect("newer");
        assert_ne!(selected, context.active_session_id);
        assert!(
            handle
                .finalize_draw(draw_turn(&context, &operation, "완료"))
                .await
        );
        assert_eq!(
            catalog.get_active_session(owner).await.expect("lookup"),
            Some(selected)
        );
        let memory = handle
            .memory
            .load(&context.active_session_id)
            .await
            .expect("draw context");
        assert_eq!(memory.turns.len(), 2 * (usize::from(existing) + 1));
        assert_eq!(memory.turns.last().expect("draw answer").content, "완료");
        quota
            .finish_draw(&operation, DrawOutcome::HandoffCompleted, None)
            .await
            .expect("settle");
        f.close().await;
    }
}

async fn plan_reserved(f: &Fixture, existing: bool, threaded: bool) -> MessageContext {
    let handle = &f.service.handle;
    let mut draw = message("8812", "!그림 풍경");
    if threaded {
        draw.thread_id = "88110".to_owned();
        draw.thread_scope = 2;
    }
    let context = handle
        .plan_draw(&MessageContext::from_incoming(&draw))
        .await
        .expect("plan");
    assert_eq!(
        context
            .session_plan
            .as_ref()
            .expect("selection")
            .target
            .creating,
        !existing
    );
    context
}

fn threaded_draw(id: &str) -> MessageContext {
    let mut draw = message(id, "!그림 새 그림");
    draw.thread_id = "88200".to_owned();
    draw.thread_scope = 2;
    MessageContext::from_incoming(&draw)
}

async fn started_draw(
    f: &Fixture,
    quota: &Enforcer,
) -> (MessageContext, chatbot_features::quota::DrawOperation) {
    let planned = f
        .service
        .handle
        .plan_draw(&threaded_draw("8821"))
        .await
        .expect("draw");
    let request = DrawRequest::new(&planned, false, Duration::from_secs(600));
    let operation = quota.reserve_draw(request, None).await.expect("reserve");
    quota.start_draw(&operation, None).await.expect("start");
    (planned, operation)
}

async fn finish_draw(
    f: &Fixture,
    quota: &Enforcer,
    context: &MessageContext,
    operation: &chatbot_features::quota::DrawOperation,
) {
    assert!(
        f.service
            .handle
            .finalize_draw(draw_turn(context, operation, "완료"))
            .await
    );
    quota
        .finish_draw(operation, DrawOutcome::HandoffCompleted, None)
        .await
        .expect("settle");
}

#[tokio::test]
async fn draw_replaces_its_original_active_session_when_it_is_the_only_evictable_slot() {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 1;
    let f = Fixture::start(setup).await;
    assert_eq!(
        run(&f, message("8829", "!질문 기존 세션")).await,
        Outcome::Success
    );
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let (draw, operation) = started_draw(&f, &quota).await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88290'",
        1,
    )
    .await;
    finish_draw(&f, &quota, &draw, &operation).await;
    assert_value(&f, "SELECT count(*) FROM session_metadata", 1).await;
    assert_value(&f, "SELECT count(*) FROM session_metadata JOIN session_catalog_active USING(session_id) WHERE thread_id='88200' AND turn_count=1", 1).await;
    assert_value(&f, "SELECT count(*) FROM session_deletion_tombstones", 1).await;
    f.close().await;
}

#[tokio::test]
async fn a_threaded_draw_and_a_question_share_one_new_session_in_both_commit_orders() {
    for (plan_ask_first, answer_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let f = full_owner().await;
        let handle = &f.service.handle;
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        let input = message("8820", "!질문 같은 스레드");
        let context = MessageContext::from_incoming(&input);
        let lock = ask_lock(&f);
        let plan = handle.resolve_question_session(&context);
        let (ask, (draw, operation)) = if plan_ask_first {
            (plan.await.expect("ask"), started_draw(&f, &quota).await)
        } else {
            let reserved = started_draw(&f, &quota).await;
            (plan.await.expect("ask"), reserved)
        };
        assert_eq!(draw.active_session_id, ask.active_session_id);
        assert_value(
            &f,
            "SELECT count(*) FROM session_metadata WHERE thread_id='88290'",
            1,
        )
        .await;
        if answer_first {
            super::stage_answer(&f, &ask, false).await;
        }
        finish_draw(&f, &quota, &draw, &operation).await;
        if !answer_first {
            super::stage_answer(&f, &ask, false).await;
        }
        drop(lock);
        assert_eq!(run(&f, input).await, Outcome::Success);
        shared_session_turns(&f).await;
        f.close().await;
    }
}

async fn shared_session_turns(f: &Fixture) {
    assert_value(f, "SELECT count(*) FROM session_metadata", 1).await;
    assert_value(
        f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88200' AND turn_count=2",
        1,
    )
    .await;
    assert_value(
        f,
        "SELECT count(*) FROM session_context_items WHERE part='recent'",
        4,
    )
    .await;
    assert_value(
        f,
        "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges'",
        0,
    )
    .await;
    assert_eq!(f.requests().len(), 1);
}

fn ask_lock(f: &Fixture) -> chatbot_features::userlock::LockGuard {
    use chatbot_features::types::LockScope;

    use crate::userlock::owner_lock_key;
    let key = owner_lock_key(ROOM, USER, LockScope::Ask).expect("owner lock");
    f.service
        .handle
        .locker
        .acquire(&key, Duration::ZERO)
        .expect("lock")
        .expect("ask")
}

async fn full_owner() -> Fixture {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 1;
    let f = Fixture::start(setup).await;
    assert_eq!(
        run(&f, message("8829", "!질문 기존 세션")).await,
        Outcome::Success
    );
    f
}

#[tokio::test]
async fn unrelated_creation_cannot_consume_the_only_reserved_slot() {
    for draw_first in [true, false] {
        let f = full_owner().await;
        let handle = &f.service.handle;
        let ask = MessageContext::from_incoming(&message("8827", "!질문 새 대화"));
        let draw = threaded_draw("8822");
        let _lock = ask_lock(&f);
        if draw_first {
            let _planned = handle.plan_draw(&draw).await.expect("draw");
            assert!(handle.resolve_question_session(&ask).await.is_none());
        } else {
            let _planned = handle.resolve_question_session(&ask).await.expect("ask");
            assert!(handle.plan_draw(&draw).await.is_none());
        }
        assert_value(
            &f,
            "SELECT count(*) FROM session_metadata WHERE thread_id='88290'",
            1,
        )
        .await;
        assert_value(&f, "SELECT count(*) FROM draw_operations", 0).await;
        f.close().await;
    }
}

#[tokio::test]
async fn reselecting_the_same_active_session_keeps_it_active_after_a_different_draw() {
    for (via_first, pruned) in [(false, false), (true, false), (false, true)] {
        let f = Fixture::start(Setup::default()).await;
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        for id in ["8820", "8829"] {
            assert_eq!(
                run(&f, message(id, "!질문 기존 세션")).await,
                Outcome::Success
            );
        }
        let (draw, operation) = started_draw(&f, &quota).await;
        if pruned {
            f.state
                .exec("DELETE FROM session_catalog_active", vec![])
                .await
                .expect("prune");
        }
        if via_first {
            assert_eq!(run(&f, message("8891", "!세션 1")).await, Outcome::Success);
        }
        assert_eq!(run(&f, message("8892", "!세션 2")).await, Outcome::Success);
        assert_value(&f,"SELECT count(*) FROM session_catalog_active JOIN session_metadata USING(session_id) WHERE seq=2",1).await;
        finish_draw(&f, &quota, &draw, &operation).await;
        assert_value(&f,"SELECT count(*) FROM session_catalog_active JOIN session_metadata USING(session_id) WHERE seq=2",1).await;
        assert_value(&f, "SELECT turn_count FROM session_metadata WHERE seq=1", 2).await;
        f.close().await;
    }
}

#[tokio::test]
async fn a_new_thread_cannot_be_redirected_while_a_draw_is_pending() {
    let f = Fixture::start(Setup::default()).await;
    assert_eq!(
        run(&f, message("8829", "!질문 기존 세션")).await,
        Outcome::Success
    );
    let planned = f
        .service
        .handle
        .plan_draw(&threaded_draw("8821"))
        .await
        .expect("plan");
    let mut incoming = message("8828", "!세션 1");
    incoming.thread_id = "88200".into();
    incoming.thread_scope = 2;
    assert_eq!(run(&f, incoming).await, Outcome::Success);
    assert_value(
        &f,
        "SELECT count(*) FROM session_thread_bindings WHERE thread_id='88200'",
        0,
    )
    .await;
    let stale = DrawRequest::new(&planned, false, Duration::from_secs(600));
    drop(planned);
    let mut incoming = message("8830", "!세션 1");
    incoming.thread_id = "88200".into();
    incoming.thread_scope = 2;
    assert_eq!(run(&f, incoming).await, Outcome::Success);
    assert_value(
        &f,
        "SELECT count(*) FROM session_thread_bindings WHERE thread_id='88200'",
        1,
    )
    .await;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    assert!(matches!(
        quota.reserve_draw(stale, None).await,
        Err(chatbot_features::quota::Error::TargetChanged)
    ));
    assert_value(&f, "SELECT count(*) FROM image_quota_usage", 0).await;
    f.close().await;
}

#[tokio::test]
async fn an_eviction_during_image_preparation_rejects_the_reservation_before_charging() {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 1;
    let f = Fixture::start(setup).await;
    assert_eq!(
        run(&f, message("8820", "!질문 앞 대화")).await,
        Outcome::Success
    );
    let context = f
        .service
        .handle
        .plan_draw(&threaded_draw("8822"))
        .await
        .expect("plan");
    let request = DrawRequest::new(&context, false, Duration::from_secs(600));
    drop(context);
    assert_eq!(
        run(&f, message("8823", "!질문 교체")).await,
        Outcome::Success
    );
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let error = quota
        .reserve_draw(request, None)
        .await
        .expect_err("evicted");
    assert!(matches!(
        error,
        chatbot_features::quota::Error::TargetChanged
    ));
    assert_value(&f, "SELECT count(*) FROM draw_operations", 0).await;
    assert_value(&f, "SELECT count(*) FROM image_quota_usage", 0).await;
    f.close().await;
}

#[tokio::test]
async fn draw_cannot_start_or_send_after_the_inbox_lease_expires_but_can_still_settle() {
    for phase in 0..=2 {
        let f = Fixture::start(Setup::default()).await;
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        let (repo, incoming) = super::admit(&f, "!그림 풍경").await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let mut meta = MessageContext::from_incoming(&incoming);
        meta.inbox_claim = Some(repo.effect_claim(&item));
        let context = f.service.handle.plan_draw(&meta).await.expect("plan");
        let request = DrawRequest::new(&context, false, Duration::from_secs(600));
        if phase == 0 {
            super::expire_processing(&f).await;
            assert!(matches!(
                quota.reserve_draw(request, None).await,
                Err(chatbot_features::quota::Error::ClaimLost)
            ));
            assert_value(&f, "SELECT count(*) FROM draw_operations", 0).await;
        } else {
            expire_reserved(&f, &quota, request, phase == 2).await;
        }
        assert_value(
            &f,
            "SELECT count(*) FROM draw_operations WHERE charged=1 AND state<>'released'",
            i64::from(phase == 2),
        )
        .await;
        f.close().await;
    }
}

async fn expire_reserved(f: &Fixture, quota: &Enforcer, request: DrawRequest, started: bool) {
    let operation = quota.reserve_draw(request, None).await.expect("reserve");
    let outcome = if started {
        expire_started(f, quota, &operation).await;
        DrawOutcome::Unknown
    } else {
        super::expire_processing(f).await;
        expect_lost(&quota.start_draw(&operation, None).await);
        DrawOutcome::Released
    };
    quota
        .finish_draw(&operation, outcome, None)
        .await
        .expect("settle");
}

#[tokio::test]
async fn activating_or_pinning_the_last_slot_cannot_orphan_a_paid_draw() {
    for pin in [false, true] {
        let f = full_owner().await;
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        let (draw, op) = started_draw(&f, &quota).await;
        if pin {
            let context = MessageContext::from_incoming(&message("8893", "!세션고정 1"));
            f.service.handle.sessions.pin(&context, "1").await;
            assert_value(&f, "SELECT pinned FROM session_metadata WHERE seq=1", 0).await;
        } else {
            assert_eq!(run(&f, message("8894", "!세션 1")).await, Outcome::Success);
            assert_value(
                &f,
                "SELECT count(*) FROM session_thread_bindings WHERE thread_id='88940'",
                0,
            )
            .await;
        }
        finish_draw(&f, &quota, &draw, &op).await;
        assert_value(
            &f,
            "SELECT turn_count FROM session_metadata WHERE thread_id='88200'",
            1,
        )
        .await;
        f.close().await;
    }
}

#[tokio::test]
async fn pinning_cannot_take_the_slot_held_by_a_question() {
    let f = full_owner().await;
    let handle = &f.service.handle;
    let meta = MessageContext::from_incoming(&message("8893", "!질문 유료 작업"));
    let ask = handle.resolve_question_session(&meta).await.expect("plan");
    handle.sessions.pin(&meta, "1").await;
    assert_value(&f, "SELECT pinned FROM session_metadata WHERE seq=1", 0).await;
    super::stage_answer(&f, &ask, false).await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88930'",
        1,
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn staging_a_question_preserves_the_pending_image_target_before_reservation() {
    let f = full_pair().await;
    let planned = f
        .service
        .handle
        .plan_draw(&threaded_draw("8821"))
        .await
        .expect("plan");
    assert_eq!(
        run(&f, message("8827", "!질문 새 세션")).await,
        Outcome::Success
    );
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88200'",
        1,
    )
    .await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88290'",
        0,
    )
    .await;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let req = DrawRequest::new(&planned, false, Duration::from_secs(600));
    let op = quota
        .reserve_draw(req, None)
        .await
        .expect("retained original target");
    quota
        .finish_draw(&op, DrawOutcome::Released, None)
        .await
        .expect("release");
    f.close().await;
}

fn expect_lost(result: &Result<(), chatbot_features::quota::Error>) {
    assert!(matches!(
        result,
        Err(chatbot_features::quota::Error::ClaimLost)
    ));
}

#[tokio::test]
async fn a_paid_preparation_recovers_without_repeating_search_or_charging_for_an_image() {
    let f = Fixture::start(Setup::default()).await;
    let (repo, incoming) = super::admit(&f, "!그림 풍경").await;
    let item = repo.claim(1).await.expect("claim").items.remove(0);
    let mut context = MessageContext::from_incoming(&incoming);
    context.inbox_claim = Some(repo.effect_claim(&item));
    let planned = f.service.handle.plan_draw(&context).await.expect("plan");
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let request = DrawRequest::new(&planned, false, Duration::from_secs(300));
    let op = quota.reserve_draw(request, None).await.expect("reserve");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    quota.begin_grounding(&op, deadline).await.expect("begin");
    super::expire_processing(&f).await;
    expect_lost(&quota.begin_grounding(&op, deadline).await);
    f.state.exec("UPDATE draw_operations SET created_at=created_at-600000, updated_at=updated_at-600000, claim_expires_at=claim_expires_at-600000",vec![]).await.expect("expire reservation");
    super::consume(&f, repo).await;
    assert_value(&f,"SELECT count(*) FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'",1).await;
    assert_value(
        &f,
        "SELECT count(*) FROM draw_operations WHERE state='released'",
        1,
    )
    .await;
    assert_eq!(quota.snapshot(USER).await.expect("quota").used, 0);
    assert_eq!(f.requests().len(), 0);
    assert_eq!(f.iris.sent().len(), 0);
    f.close().await;
}

async fn expire_started(
    f: &Fixture,
    quota: &Enforcer,
    operation: &chatbot_features::quota::DrawOperation,
) {
    quota.start_draw(operation, None).await.expect("start");
    quota.check_draw(operation).await.expect("current");
    super::expire_processing(f).await;
    expect_lost(&quota.check_draw(operation).await);
}

#[tokio::test]
async fn pin_after_reselection_cannot_evict_the_slot_for_a_paid_draw() {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 2;
    let f = Fixture::start(setup).await;
    for id in ["8831", "8832"] {
        assert_eq!(
            run(&f, message(id, "!질문 기존 세션")).await,
            Outcome::Success
        );
    }
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let (draw, op) = started_draw(&f, &quota).await;
    assert_eq!(run(&f, message("8833", "!세션 2")).await, Outcome::Success);
    let meta = MessageContext::from_incoming(&message("8834", "!세션고정 1"));
    f.service.handle.sessions.pin(&meta, "1").await;
    assert_value(&f, "SELECT pinned FROM session_metadata WHERE seq=1", 0).await;
    finish_draw(&f, &quota, &draw, &op).await;
    assert_value(&f, "SELECT count(*) FROM session_metadata WHERE seq=1", 0).await;
    assert_value(&f, "SELECT count(*) FROM session_catalog_active JOIN session_metadata USING(session_id) WHERE seq=2", 1).await;
    assert_value(
        &f,
        "SELECT turn_count FROM session_metadata WHERE thread_id='88200'",
        1,
    )
    .await;
    f.close().await;
}

async fn full_pair() -> Fixture {
    let mut setup = Setup::default();
    setup.options.sessions.max_count = 2;
    let f = Fixture::start(setup).await;
    for id in ["8820", "8829"] {
        assert_eq!(
            run(&f, message(id, "!질문 기존 세션")).await,
            Outcome::Success
        );
    }
    f
}

#[tokio::test]
async fn a_reselected_session_and_paid_draw_leave_no_slot_for_a_competing_question() {
    let f = full_pair().await;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let mut input = threaded_draw("8840");
    input.thread_id = "88400".into();
    input.observed_thread_id = "88400".into();
    let draw = f.service.handle.plan_draw(&input).await.expect("draw");
    let operation = quota
        .reserve_draw(
            DrawRequest::new(&draw, false, Duration::from_secs(600)),
            None,
        )
        .await
        .expect("reserve");
    quota.start_draw(&operation, None).await.expect("start");
    assert_eq!(run(&f, message("8841", "!세션 2")).await, Outcome::Success);
    let lock = ask_lock(&f);
    let mut ask = message("8842", "!질문 첫 세션");
    ask.thread_id = "88200".into();
    ask.thread_scope = 2;
    let question = MessageContext::from_incoming(&ask);
    let answer = f.service.handle.resolve_question_session(&question).await;
    assert!(
        answer.is_none(),
        "the only eviction slot belongs to the draw"
    );
    drop(lock);
    finish_draw(&f, &quota, &draw, &operation).await;
    assert_value(
        &f,
        "SELECT turn_count FROM session_metadata WHERE thread_id='88400'",
        1,
    )
    .await;
    assert_value(&f, "SELECT count(*) FROM session_catalog_active JOIN session_metadata USING(session_id) WHERE seq=2", 1).await;
    f.close().await;
}

#[tokio::test]
async fn an_already_settled_draw_does_not_prevent_a_question_from_using_its_slot() {
    let f = full_pair().await;
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let (draw, operation) = started_draw(&f, &quota).await;
    let meta = MessageContext::from_incoming(&message("8843", "!질문 새 세션"));
    let lock = ask_lock(&f);
    let planned = f
        .service
        .handle
        .resolve_question_session(&meta)
        .await
        .expect("question");
    finish_draw(&f, &quota, &draw, &operation).await;
    drop(draw);
    f.service.handle.sessions.pin(&meta, "2").await;
    assert_value(&f, "SELECT pinned FROM session_metadata WHERE seq=2", 1).await;
    super::stage_answer(&f, &planned, false).await;
    assert_value(&f, "SELECT count(*) FROM session_metadata WHERE seq=1", 0).await;
    assert_value(
        &f,
        "SELECT count(*) FROM session_metadata WHERE thread_id='88430'",
        1,
    )
    .await;
    drop(lock);
    f.close().await;
}

#[tokio::test]
async fn reindexing_an_existing_thread_cannot_consume_a_paid_draw_reservation() {
    let f = full_owner().await;
    f.state
        .exec("UPDATE session_catalog_index SET expires_at=1", vec![])
        .await
        .expect("expire index");
    let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
    let (draw, operation) = started_draw(&f, &quota).await;
    let lock = ask_lock(&f);
    let mut input = message("8844", "!질문 이전 대화");
    input.thread_id = "88290".into();
    input.thread_scope = 2;
    let question = MessageContext::from_incoming(&input);
    let answer = f.service.handle.resolve_question_session(&question).await;
    assert!(answer.is_none(), "expired index needs a catalog slot");
    drop(lock);
    finish_draw(&f, &quota, &draw, &operation).await;
    assert_value(&f, "SELECT count(*) FROM session_catalog_index", 1).await;
    assert_value(
        &f,
        "SELECT turn_count FROM session_metadata WHERE thread_id='88200'",
        1,
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn unindexed_unfinished_answers_retain_their_slot_before_a_paid_draw_starts() {
    for delivered in [true, false] {
        let mut setup = Setup::default();
        setup.options.sessions.max_count = 1;
        let f = Fixture::start(setup).await;
        let incoming = message("8845", "!질문 복귀");
        let answer = super::pending_answer(&f, &incoming, delivered).await;
        let id = answer.active_session_id.clone();
        drop(answer);
        let catalog =
            chatbot_state::session::Catalog::new(Arc::clone(&f.state.db), Duration::from_hours(1));
        catalog.pin_session(&id, None).await.expect("pin");
        f.state
            .exec("UPDATE session_catalog_index SET expires_at=1", vec![])
            .await
            .expect("expire index");
        let planned = f.service.handle.plan_draw(&threaded_draw("8846")).await;
        assert!(
            planned.is_none(),
            "the unfinished answer owns the last slot"
        );
        assert_eq!(run(&f, incoming).await, Outcome::Success);
        assert_value(
            &f,
            "SELECT turn_count FROM session_metadata WHERE pinned=1",
            1,
        )
        .await;
        assert_value(&f, "SELECT count(*) FROM session_catalog_index", 1).await;
        assert_eq!(f.requests().len(), 0);
        f.close().await;
    }
}

#[tokio::test]
async fn two_unfinished_answers_for_one_session_reserve_only_one_slot() {
    for expire in [true, false] {
        let mut setup = Setup::default();
        setup.options.sessions.max_count = 2;
        let f = Fixture::start(setup).await;
        let original = message("8847", "!질문 첫 번째");
        let first = super::pending_answer(&f, &original, true).await;
        let mut follow = message("8848", "!질문 두 번째");
        follow.thread_id = "88470".to_owned();
        follow.thread_scope = 2;
        let second = super::pending_answer(&f, &follow, false).await;
        assert_eq!(first.active_session_id, second.active_session_id);
        drop((first, second));
        if expire {
            f.state
                .exec("DELETE FROM session_catalog_index", vec![])
                .await
                .expect("expire");
        }
        let quota = Enforcer::new(Arc::clone(&f.state.db), 4);
        let (draw, operation) = started_draw(&f, &quota).await;
        assert_eq!(run(&f, original).await, Outcome::Success);
        finish_draw(&f, &quota, &draw, &operation).await;
        assert_value(&f, "SELECT count(*) FROM session_catalog_index", 2).await;
        assert_value(
            &f,
            "SELECT count(*) FROM session_metadata WHERE turn_count=1",
            2,
        )
        .await;
        f.close().await;
    }
}
