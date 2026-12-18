use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{Fixture, LEASE, ROOM, USER, request, text};
use crate::{DrawOperation, DrawOutcome, DrawRequest, DrawState, Error};
use chatbot_features::types::{MessageContext, ThreadId, UserId};

async fn reserved(fixture: &Fixture, message_id: &str) -> DrawOperation {
    fixture
        .reserve(request(message_id))
        .await
        .expect("reserve draw")
}

#[tokio::test]
async fn one_canonical_message_reserves_and_charges_once() {
    let fixture = Fixture::open(5).await;
    let mut reservations = JoinSet::new();
    for _ in 0..8 {
        let enforcer = Arc::clone(&fixture.enforcer);
        reservations.spawn(async move { enforcer.reserve_draw(canonical(), None).await });
    }
    let operations: Vec<DrawOperation> = reservations
        .join_all()
        .await
        .into_iter()
        .map(|reserved| reserved.expect("reserve draw"))
        .collect();
    let created: Vec<&DrawOperation> = operations
        .iter()
        .filter(|operation| operation.new)
        .collect();
    let remaining: Vec<Option<i64>> = operations
        .iter()
        .map(|operation| operation.remaining)
        .collect();
    assert_eq!((created.len(), remaining), (1, vec![Some(4); 8]));
    assert_eq!(fixture.usage().await, 1);
    assert_eq!(
        claim_transitions(&fixture, created[0]).await,
        [true, true, false, true]
    );
    let replayed = fixture.reserve(canonical()).await.expect("replay draw");
    assert_eq!(
        (replayed.new, replayed.state),
        (false, DrawState::HandoffCompleted)
    );
    let moved = fixture
        .reserve(DrawRequest {
            user_id: UserId::parse("other"),
            ..canonical()
        })
        .await;
    assert!(matches!(moved, Err(Error::OwnerMismatch)), "{moved:?}");
    fixture.close().await;
}

fn canonical() -> DrawRequest {
    DrawRequest {
        session_id: "session".to_owned(),
        ..request("canonical-one")
    }
}

async fn claim_transitions(fixture: &Fixture, original: &DrawOperation) -> [bool; 4] {
    let enforcer = &fixture.enforcer;
    let wrong = DrawOperation {
        claim_token: "other-claim".to_owned(),
        ..original.clone()
    };
    let wrong_start = lost(&enforcer.start_draw(&wrong, None).await);
    let early_check = lost(&enforcer.check_draw(original).await);
    enforcer
        .start_draw(original, None)
        .await
        .expect("start draw");
    let live_check = lost(&enforcer.check_draw(original).await);
    let second_start = lost(&enforcer.start_draw(original, None).await);
    enforcer
        .finish_draw(original, DrawOutcome::HandoffCompleted, None)
        .await
        .expect("finish draw");
    [wrong_start, early_check, live_check, second_start]
}

fn lost<T>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::ClaimLost))
}

async fn crash(fixture: &Fixture, started: bool) -> DrawOperation {
    let operation = reserved(fixture, "crash").await;
    if started {
        fixture
            .enforcer
            .start_draw(&operation, None)
            .await
            .expect("start draw");
    }
    fixture
        .exec(
            "UPDATE draw_operations SET claim_expires_at = ?1 WHERE message_id = ?2",
            vec![Value::Integer(super::now_ms() - 1_000), text("crash")],
        )
        .await;
    operation
}

async fn late_claims_lost(fixture: &Fixture, operation: &DrawOperation) -> [bool; 2] {
    let start = fixture.enforcer.start_draw(operation, None).await;
    let finish = fixture
        .enforcer
        .finish_draw(operation, DrawOutcome::HandoffCompleted, None)
        .await;
    [lost(&start), lost(&finish)]
}

#[tokio::test]
async fn expired_claim_before_provider_is_reclaimed_and_recharged_once() {
    let fixture = Fixture::open(5).await;
    let operation = crash(&fixture, false).await;
    let replayed = reserved(&fixture, "crash").await;
    let replay_usage = fixture.usage().await;
    let late = late_claims_lost(&fixture, &operation).await;
    reserved(&fixture, "crash").await;
    assert_eq!(
        (replayed.new, replayed.state, replay_usage, late),
        (true, DrawState::Reserved, 1, [true, true])
    );
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn expired_claim_after_provider_becomes_unknown_without_repeating() {
    let fixture = Fixture::open(5).await;
    let operation = crash(&fixture, true).await;
    let replayed = reserved(&fixture, "crash").await;
    let replay_usage = fixture.usage().await;
    let late = late_claims_lost(&fixture, &operation).await;
    reserved(&fixture, "crash").await;
    assert_eq!(
        (replayed.new, replayed.state, replay_usage, late),
        (false, DrawState::Unknown, 1, [true, true])
    );
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn started_draw_released_with_a_live_claim_is_refunded_once() {
    let fixture = Fixture::open(5).await;
    let operation = reserved(&fixture, "unsent").await;
    fixture
        .enforcer
        .start_draw(&operation, None)
        .await
        .expect("start draw");
    fixture
        .enforcer
        .finish_draw(&operation, DrawOutcome::Released, None)
        .await
        .expect("release draw");
    let again = fixture
        .enforcer
        .finish_draw(&operation, DrawOutcome::Released, None)
        .await;
    assert!(lost(&again), "{again:?}");
    assert_eq!(fixture.usage().await, 0);
    fixture.close().await;
}

#[tokio::test]
async fn started_draw_with_an_expired_claim_is_not_released() {
    let fixture = Fixture::open(5).await;
    let operation = crash(&fixture, true).await;
    let released = fixture
        .enforcer
        .finish_draw(&operation, DrawOutcome::Released, None)
        .await;
    assert!(lost(&released), "{released:?}");
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn missing_identity_and_denied_quota_write_nothing() {
    let fixture = Fixture::open(1).await;
    fixture.set_usage(1).await;
    let missing = fixture.reserve(request("")).await;
    assert!(
        matches!(missing, Err(Error::MissingIdentity)),
        "{missing:?}"
    );
    let whitespace = fixture.reserve(request("   ")).await;
    assert!(
        matches!(whitespace, Err(Error::MissingIdentity)),
        "{whitespace:?}"
    );
    let mut no_room = request("no-room");
    no_room.room_id = None;
    assert!(matches!(
        fixture.reserve(no_room).await,
        Err(Error::MissingIdentity)
    ));
    let mut no_user = request("no-user");
    no_user.user_id = None;
    assert!(matches!(
        fixture.reserve(no_user).await,
        Err(Error::MissingIdentity)
    ));
    let mut leaseless = request("leaseless");
    leaseless.lease = Duration::ZERO;
    assert!(matches!(
        fixture.reserve(leaseless).await,
        Err(Error::MissingIdentity)
    ));
    let denied = fixture
        .reserve(request("denied"))
        .await
        .expect_err("quota exceeded");
    assert!(
        matches!(denied, Error::Exceeded { used: 1, limit: 1 }),
        "{denied:?}"
    );
    assert!(denied.is_exceeded());
    let count: i64 = fixture
        .scalar("SELECT count(message_id) FROM draw_operations", Vec::new())
        .await;
    assert_eq!(count, 0);
    let mut exempt = request("denied");
    exempt.exempt = true;
    let operation = fixture.reserve(exempt).await.expect("exempt reservation");
    assert_eq!((operation.new, operation.remaining), (true, None));
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn nonpositive_limit_reserves_without_charging() {
    let fixture = Fixture::open(0).await;
    let operation = reserved(&fixture, "unlimited").await;
    assert_eq!((operation.new, operation.remaining), (true, None));
    assert_eq!(fixture.usage().await, 0);
    let charged: bool = fixture
        .scalar(
            "SELECT charged FROM draw_operations WHERE message_id = ?1",
            vec![text("unlimited")],
        )
        .await;
    assert!(!charged);
    fixture.close().await;
}

#[tokio::test]
async fn released_draw_is_reclaimed_only_for_the_same_target() {
    let fixture = Fixture::open(5).await;
    let operation = reserved(&fixture, "released").await;
    fixture
        .enforcer
        .finish_draw(&operation, DrawOutcome::Released, None)
        .await
        .expect("release draw");
    assert_eq!(fixture.usage().await, 0);
    let mut moved = request("released");
    moved.thread_id = ThreadId::parse("thread");
    assert!(matches!(
        fixture.reserve(moved).await,
        Err(Error::TargetChanged)
    ));
    let reclaimed = reserved(&fixture, "released").await;
    assert_eq!(
        (reclaimed.new, reclaimed.state, reclaimed.remaining),
        (true, DrawState::Reserved, Some(4))
    );
    assert_ne!(reclaimed.claim_token, operation.claim_token);
    assert_eq!(reclaimed.claim_token.len(), 26);
    assert!(
        reclaimed
            .claim_token
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || (b'2'..=b'7').contains(&byte))
    );
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn settlement_keeps_a_shorter_caller_deadline() {
    let fixture = Fixture::open(5).await;
    let operation = reserved(&fixture, "short-settlement").await;
    let (entered, holding) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let db = Arc::clone(&fixture.state.db);
    let held = tokio::spawn(async move {
        db.write(WriteOptions::default(), move |_| {
            entered.send(()).map_err(drop)?;
            released.recv().map_err(drop)
        })
        .await
    });
    while holding.try_recv().is_err() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let started = Instant::now();
    let settled = fixture
        .enforcer
        .finish_draw(
            &operation,
            DrawOutcome::Released,
            Some(started + Duration::from_millis(50)),
        )
        .await;
    assert!(matches!(settled, Err(Error::Expired)), "{settled:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    release.send(()).expect("release held writer");
    held.await.expect("join held writer").expect("held writer");
    assert_eq!(fixture.draw_state("short-settlement").await, "reserved");
    assert_eq!(fixture.usage().await, 1);
    fixture.close().await;
}

#[test]
fn requests_follow_the_outbound_thread_of_their_message() {
    let mut context = MessageContext {
        canonical_message_id: "message".to_owned(),
        room_id: ROOM.to_owned(),
        user_id: USER.to_owned(),
        active_session_id: "session".to_owned(),
        thread_id: " thread ".to_owned(),
        thread_scope: 2,
        ..MessageContext::default()
    };
    let threaded = DrawRequest::new(&context, false, LEASE);
    assert_eq!(
        (threaded.thread_id_str(), threaded.thread_scope),
        ("thread", 2)
    );
    context.thread_replies = Some(false);
    let flat = DrawRequest::new(&context, true, LEASE);
    assert_eq!(
        (
            flat.message_id.as_str(),
            flat.room_id
                .as_ref()
                .map(chatbot_features::types::RoomId::as_str),
            flat.user_id.as_ref().map(UserId::as_str),
            flat.session_id.as_str(),
            flat.thread_id_str(),
            flat.thread_scope,
            flat.exempt,
        ),
        ("message", Some(ROOM), Some(USER), "session", "", 0, true)
    );
}
