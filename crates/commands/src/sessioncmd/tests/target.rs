use chatbot_features::types::LockScope;
use chatbot_session::SessionOwner;
use chatbot_state::testsupport::text;

use super::{Fixture, LIMITS, context};
use crate::sessioncmd::Error;

const PARTS: &str = "SELECT count(*) FROM session_context_parts WHERE session_id = ?1";
const TURNS: &str = "SELECT turn_count FROM session_metadata WHERE session_id = ?1";

async fn seed_selected_with_memory(fixture: &Fixture) -> String {
    let session = fixture.seed(1, "", "").await;
    let owner = SessionOwner::new(super::ROOM, super::USER);
    let catalog = &fixture.controller.stores.catalog;
    catalog
        .set_active_session(owner, &session, None)
        .await
        .expect("select");
    fixture
        .exec(
            "INSERT INTO session_context_parts(session_id, part, body, expires_at) VALUES (?1, 'state', '{}', NULL)",
            vec![text(&session)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_metadata SET turn_count = 3 WHERE session_id = ?1",
            vec![text(&session)],
        )
        .await;
    session
}

#[tokio::test]
async fn reset_clears_memory_and_turns_of_the_resolved_session() {
    let fixture = Fixture::open(LIMITS).await;
    let session = seed_selected_with_memory(&fixture).await;
    fixture.controller.reset(&context("")).await;
    assert_eq!(fixture.replies(), ["reset_done"]);
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 0);
    assert_eq!(fixture.scalar::<i64>(TURNS, &session).await, 0);
    let scopes: Vec<LockScope> = fixture
        .locks()
        .into_iter()
        .map(|(scope, _)| scope)
        .collect();
    let want = [
        LockScope::Session,
        LockScope::Ask,
        LockScope::Draw,
        LockScope::Image,
    ];
    assert_eq!(scopes, want);
    assert!(
        fixture
            .locks()
            .iter()
            .all(|(_, session)| session.is_empty())
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn busy_target_keeps_memory_and_reports_failure() {
    let fixture = Fixture::open(LIMITS).await;
    let session = seed_selected_with_memory(&fixture).await;
    fixture.refuse(LockScope::Draw);
    let error = fixture
        .controller
        .reset_target(&context(""), None)
        .await
        .expect_err("busy");
    assert!(
        matches!(error, Error::TargetBusy(LockScope::Draw)),
        "{error}"
    );
    fixture.controller.reset(&context("")).await;
    assert_eq!(fixture.replies(), ["reset_failed"]);
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 1);
    assert_eq!(fixture.scalar::<i64>(TURNS, &session).await, 3);
    fixture.state.close().await;
}

#[tokio::test]
async fn reset_without_a_session_changes_nothing() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.controller.reset(&context("")).await;
    assert_eq!(fixture.replies(), ["reset_done"]);
    assert_eq!(fixture.locks().len(), 4);
    assert_eq!(fixture.metadata_rows().await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn targets_need_a_room_and_a_user() {
    let fixture = Fixture::open(LIMITS).await;
    let mut message = context("");
    message.room_id = " ".to_owned();
    let room = fixture.controller.snapshot_target(&message).await;
    assert!(matches!(room, Err(Error::TargetRoomRequired)));
    message = context("");
    message.user_id = String::new();
    let user = fixture.controller.reset_target(&message, None).await;
    assert!(matches!(user, Err(Error::TargetUserRequired)));
    assert_eq!(fixture.locks(), []);
    fixture.state.close().await;
}

#[tokio::test]
async fn reset_preserves_memory_until_a_delivered_reply_is_finalized() {
    use chatbot_quota::usage::{QuestionSettlement, ReplyState, SettlementOptions};
    use sqlitedb::WriteOptions;
    let fixture = Fixture::open(LIMITS).await;
    let session = seed_selected_with_memory(&fixture).await;
    super::delete::stage(&fixture, &session).await;
    let id = format!("message:{session}");
    let replies = &fixture.controller.stores.replies;
    let settle = |settlement| {
        let options = SettlementOptions {
            claim: None,
            write: WriteOptions::default(),
        };
        replies.transition(&id, settlement, options)
    };
    settle(QuestionSettlement::Delivered)
        .await
        .expect("delivered");
    let result = fixture.controller.reset_target(&context(""), None).await;
    assert!(matches!(
        result,
        Err(Error::Session(
            chatbot_session::SessionError::RepliesPending
        ))
    ));
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 1);
    assert_eq!(fixture.scalar::<i64>(TURNS, &session).await, 3);
    assert_eq!(
        replies
            .load_reply(&id)
            .await
            .expect("load")
            .expect("reply")
            .state,
        ReplyState::Delivered
    );
    settle(QuestionSettlement::Cleared).await.expect("finalize");
    fixture
        .controller
        .reset_target(&context(""), None)
        .await
        .expect("reset");
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 0);
    assert_eq!(fixture.scalar::<i64>(TURNS, &session).await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn audited_reset_rolls_back_memory_when_the_audit_insert_fails() {
    use chatbot_admin::audit::{AuditLog, Event, ListOptions};

    use std::sync::Arc;
    use std::time::Duration;
    let fixture = Fixture::open(LIMITS).await;
    let session = seed_selected_with_memory(&fixture).await;
    let audit = AuditLog::new(Arc::clone(&fixture.state.db), 100, Duration::from_hours(24));
    fixture.exec("CREATE TRIGGER fail_reset_audit BEFORE INSERT ON chatbot_admin_audit BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END", vec![]).await;
    let event = Event {
        action: "session_reset".into(),
        admin_user_id: "admin".into(),
        room_id: super::ROOM.into(),
        user_id: super::USER.into(),
        ..Event::default()
    };
    let reset = fixture
        .controller
        .reset_target(&context(""), Some((audit.clone(), event.clone())))
        .await;
    assert!(matches!(reset, Err(Error::Audit(_))));
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 1);
    assert_eq!(fixture.scalar::<i64>(TURNS, &session).await, 3);
    assert_eq!(
        audit
            .list(ListOptions::default())
            .await
            .expect("audit")
            .items
            .len(),
        0
    );
    fixture.exec("DROP TRIGGER fail_reset_audit", vec![]).await;
    fixture
        .controller
        .reset_target(&context(""), Some((audit.clone(), event)))
        .await
        .expect("reset");
    assert_eq!(fixture.scalar::<i64>(PARTS, &session).await, 0);
    assert_eq!(
        audit
            .list(ListOptions::default())
            .await
            .expect("audit")
            .items
            .len(),
        1
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn reset_checks_for_in_flight_work_before_the_first_session_is_published() {
    for scope in [LockScope::Ask, LockScope::Draw, LockScope::Image] {
        let fixture = Fixture::open(LIMITS).await;
        fixture.refuse(scope);
        let result = fixture.controller.reset_target(&context(""), None).await;
        assert!(matches!(result, Err(Error::TargetBusy(held)) if held == scope));
        assert_eq!(fixture.metadata_rows().await, 0);
        assert_eq!(fixture.replies().len(), 0);
        fixture.state.close().await;
    }
}
