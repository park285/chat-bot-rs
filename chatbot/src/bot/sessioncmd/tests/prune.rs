use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use super::delete::stage;
use super::{Fixture, LIMITS, ROOM, USER, context, fail_trigger};
use crate::bot::sessioncmd::{Error, Limits, PrunePolicy, prune_sessions};
use crate::bot::usage::{Answer, Content, Reply, Tokens};
use crate::session::{SessionId, SessionMetadata, SessionOwner};
use crate::storage::statedb::unix_ms;
use crate::tests::support::text;

const EXISTS: &str = "SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1)";
const TOMBSTONE: &str = "SELECT state FROM session_deletion_tombstones WHERE session_id = ?1";
const LIVE_PART: &str = "INSERT INTO session_context_parts(session_id, part, body, expires_at) VALUES (?1, 'state', '{}', ?2)";

async fn seed_for(fixture: &Fixture, owner: SessionOwner<'_>, seq: i64) -> String {
    let session_id = SessionId::generate().expect("session id").into_inner();
    let metadata = SessionMetadata {
        session_id: session_id.clone(),
        room_id: owner.room_id.to_owned(),
        user_id: owner.user_id.to_owned(),
        seq,
        ..SessionMetadata::default()
    };
    fixture
        .controller
        .stores
        .metadata
        .upsert(&metadata, None)
        .await
        .expect("seed metadata");
    fixture
        .controller
        .stores
        .catalog
        .set_active_session(owner, &session_id, None)
        .await
        .expect("seed catalog");
    session_id
}

async fn seed_unindexed(fixture: &Fixture, seq: i64, updated_at: i64, pinned: bool) -> String {
    let session_id = SessionId::generate().expect("session id").into_inner();
    fixture
        .exec(
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES (?1, ?2, ?3, '', ?4, '', 0, ?5, ?6, ?6)",
            vec![
                text(&session_id),
                text(ROOM),
                text(USER),
                Value::Integer(seq),
                Value::Integer(i64::from(pinned)),
                Value::Integer(updated_at),
            ],
        )
        .await;
    session_id
}

async fn run_prune(fixture: &Fixture, policy: PrunePolicy, limit: usize) -> usize {
    fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            prune_sessions(tx, policy, limit, |_, _| false)
        })
        .await
        .expect("prune sessions")
}

async fn seed_draw(fixture: &Fixture, session_id: &str, state: &str) {
    let terminal_at = matches!(state, "reserved" | "provider_started")
        .then_some(Value::Null)
        .unwrap_or(Value::Integer(1_000));
    fixture
        .exec(
            "INSERT INTO draw_operations(message_id, room_id, user_id, session_id, thread_id, thread_scope, quota_date, charged, remaining, state, claim_token, claim_expires_at, created_at, updated_at, terminal_at) VALUES (?1, ?2, ?3, ?4, '', 0, '2026-12-13', 1, 4, ?5, 'claim', 9999999999999, 1000, 1000, ?6)",
            vec![
                text(&format!("draw:{session_id}:{state}")),
                text(ROOM),
                text(USER),
                text(session_id),
                text(state),
                terminal_at,
            ],
        )
        .await;
}

async fn mark_delivered(fixture: &Fixture, session_id: &str) {
    fixture
        .exec(
            "UPDATE question_reply_outbox SET state = 'delivered', delivered_at = 1000 WHERE active_session_id = ?1",
            vec![text(session_id)],
        )
        .await;
}

async fn stage_for_thread(fixture: &Fixture, session_id: &str, thread_id: &str) {
    let reply = Reply {
        canonical_message_id: format!("message:{session_id}"),
        user_id: USER.to_owned(),
        room_id: ROOM.to_owned(),
        thread_id: thread_id.to_owned(),
        thread_scope: 2,
        client_request_id: format!("request:{session_id}"),
        rich_text: false,
        reply_text: "private answer".to_owned(),
        content: Content::Answer(Box::new(Answer {
            storage_text: "private storage".to_owned(),
            tokens: Tokens {
                total: 5,
                ..Tokens::default()
            },
            active_session_id: session_id.to_owned(),
            ..Answer::default()
        })),
    };
    fixture
        .controller
        .stores
        .replies
        .stage_reply(reply, WriteOptions::default())
        .await
        .expect("stage reply");
}

#[tokio::test]
async fn create_prunes_expired_non_active_sessions_before_live_ones() {
    let limits = Limits {
        max_count: 3,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let pinned = fixture.seed(1, "t1", "").await;
    let live = fixture.seed(2, "t2", "").await;
    let expired = fixture.seed(3, "t3", "").await;
    let active = fixture.seed(4, "t4", "").await;
    fixture.controller.pin(&context(""), "1").await;
    let future = Value::Integer(unix_ms(SystemTime::now()) + 3_600_000);
    fixture.exec(LIVE_PART, vec![text(&live), future]).await;
    let mut message = context("t5");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["pinned 1", "new 5"]);
    assert_eq!(fixture.metadata_rows().await, 3);
    assert!(fixture.scalar::<bool>(EXISTS, &pinned).await);
    assert!(fixture.scalar::<bool>(EXISTS, &active).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &expired).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &live).await);
    assert_eq!(
        fixture.scalar::<String>(TOMBSTONE, &expired).await,
        "deleted"
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn create_prefers_evicting_expired_shell_over_live_context_session() {
    let limits = Limits {
        max_count: 3,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let live = fixture.seed(1, "t1", "").await;
    let expired = fixture.seed(2, "t2", "").await;
    let active = fixture.seed(3, "t3", "").await;
    let future = Value::Integer(unix_ms(SystemTime::now()) + 3_600_000);
    fixture.exec(LIVE_PART, vec![text(&live), future]).await;
    let mut message = context("t4");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["new 4"]);
    assert_eq!(fixture.metadata_rows().await, 3);
    assert!(fixture.scalar::<bool>(EXISTS, &live).await);
    assert!(fixture.scalar::<bool>(EXISTS, &active).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &expired).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn resolve_question_prunes_excess_and_blocks_when_pending_replies_fill_cap() {
    let limits = Limits {
        max_count: 2,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let mut seeded = Vec::new();
    for seq in 1..=4 {
        seeded.push(fixture.seed(seq, &format!("root-{seq}"), "").await);
    }
    let mut next = context("");
    next.chat_log_id = "root-5".to_owned();
    fixture
        .controller
        .resolve_question_session(&mut next)
        .await
        .expect("prune excess and create");
    assert_eq!(fixture.metadata_rows().await, 2);
    for removed in &seeded[..3] {
        assert!(!fixture.scalar::<bool>(EXISTS, removed).await);
        assert_eq!(
            fixture.scalar::<String>(TOMBSTONE, removed).await,
            "deleted"
        );
    }
    assert!(fixture.scalar::<bool>(EXISTS, &seeded[3]).await);
    assert!(
        fixture
            .scalar::<bool>(EXISTS, &next.active_session_id)
            .await
    );
    stage_for_thread(&fixture, &seeded[3], "root-4").await;
    stage_for_thread(&fixture, &next.active_session_id, "root-5").await;
    let mut blocked = context("");
    blocked.chat_log_id = "root-6".to_owned();
    let error = fixture
        .controller
        .resolve_question_session(&mut blocked)
        .await
        .expect_err("pending replies block eviction");
    assert!(matches!(error, Error::MaxCount(2)), "{error}");
    assert_eq!(fixture.metadata_rows().await, 2);
    fixture.state.close().await;
}

#[tokio::test]
async fn periodic_prune_trims_overflow_while_protecting_pinned_active_and_pending() {
    let fixture = Fixture::open(LIMITS).await;
    let owner1 = SessionOwner::new(ROOM, USER);
    let pinned = seed_for(&fixture, owner1, 1).await;
    let old_drop = seed_for(&fixture, owner1, 2).await;
    let pending = seed_for(&fixture, owner1, 3).await;
    let newer_drop = seed_for(&fixture, owner1, 4).await;
    let active = seed_for(&fixture, owner1, 5).await;
    fixture.controller.pin(&context(""), "1").await;
    stage(&fixture, &pending).await;
    let owner2 = SessionOwner::new(ROOM, "user2");
    let other1 = seed_for(&fixture, owner2, 1).await;
    let other2 = seed_for(&fixture, owner2, 2).await;
    let other3 = seed_for(&fixture, owner2, 3).await;
    let other4 = seed_for(&fixture, owner2, 4).await;
    let policy = PrunePolicy {
        max_count: 2,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 20).await, 4);
    for kept in [&pinned, &pending, &active, &other3, &other4] {
        assert!(fixture.scalar::<bool>(EXISTS, kept).await);
    }
    for gone in [&old_drop, &newer_drop, &other1, &other2] {
        assert!(!fixture.scalar::<bool>(EXISTS, gone).await);
        assert_eq!(fixture.scalar::<String>(TOMBSTONE, gone).await, "deleted");
    }
    fixture.state.close().await;
}

#[tokio::test]
async fn periodic_prune_removes_stale_unindexed_metadata_respecting_ttl_and_limit() {
    let fixture = Fixture::open(LIMITS).await;
    let now = unix_ms(SystemTime::now());
    let stale_one = seed_unindexed(&fixture, 1, 1_000, false).await;
    let stale_two = seed_unindexed(&fixture, 2, 2_000, false).await;
    let stale_pinned = seed_unindexed(&fixture, 3, 1_000, true).await;
    let fresh = seed_unindexed(&fixture, 4, now, false).await;
    let live_ctx = seed_unindexed(&fixture, 5, 1_000, false).await;
    fixture
        .exec(
            LIVE_PART,
            vec![text(&live_ctx), Value::Integer(now + 60_000)],
        )
        .await;
    let policy = PrunePolicy {
        max_count: 20,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 0).await, 0);
    assert_eq!(run_prune(&fixture, policy, 1).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &stale_one).await);
    assert!(fixture.scalar::<bool>(EXISTS, &stale_two).await);
    assert_eq!(run_prune(&fixture, policy, 10).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &stale_two).await);
    for kept in [&stale_pinned, &fresh, &live_ctx] {
        assert!(fixture.scalar::<bool>(EXISTS, kept).await);
    }
    fixture.state.close().await;
}

#[tokio::test]
async fn active_draw_operations_and_delivered_replies_and_tombstones_are_protected() {
    let limits = Limits {
        max_count: 4,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let reserved = fixture.seed(1, "t1", "").await;
    let delivered = fixture.seed(2, "t2", "").await;
    let deleting = fixture.seed(3, "t3", "").await;
    let finished_draw = fixture.seed(4, "t4", "").await;
    let started_draw = fixture.seed(5, "t5", "").await;
    seed_draw(&fixture, &reserved, "reserved").await;
    stage_for_thread(&fixture, &delivered, "t2").await;
    mark_delivered(&fixture, &delivered).await;
    fixture.begin_deletion(&deleting).await;
    seed_draw(&fixture, &finished_draw, "handoff_completed").await;
    seed_draw(&fixture, &started_draw, "provider_started").await;
    let policy = PrunePolicy {
        max_count: 4,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 10).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &finished_draw).await);
    let mut created = context("t6");
    fixture.controller.create(&mut created).await;
    assert_eq!(fixture.replies(), ["max_count 4"]);
    for kept in [&reserved, &delivered, &deleting, &started_draw] {
        assert!(fixture.scalar::<bool>(EXISTS, kept).await);
    }
    fixture.state.close().await;
}

#[tokio::test]
async fn create_without_sequence_counter_preserves_monotonic_seq_after_prune() {
    let limits = Limits {
        max_count: 1,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let existing = fixture.seed(5, "t1", "").await;
    fixture
        .exec("DELETE FROM session_sequence_counters", Vec::new())
        .await;
    let mut created = context("t2");
    fixture.controller.create(&mut created).await;
    assert_eq!(fixture.replies(), ["new 6"]);
    assert!(!fixture.scalar::<bool>(EXISTS, &existing).await);
    fixture.controller.pin(&context(""), "6").await;
    fixture
        .exec("DELETE FROM session_sequence_counters", Vec::new())
        .await;
    let mut rejected = context("t3");
    fixture.controller.create(&mut rejected).await;
    let counters: i64 = fixture
        .state
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM session_sequence_counters",
                [],
                |row| row.get(0),
            )
            .map_err(|source| sqlitedb::Error::Sqlite {
                action: "count counters",
                source,
            })
        })
        .await
        .expect("count counters");
    assert_eq!(counters, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn create_rollback_after_prune_restores_evicted_sessions_and_tombstones() {
    let limits = Limits {
        max_count: 1,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let existing = fixture.seed(1, "t1", "").await;
    let trigger = fail_trigger("metadata_down", "BEFORE INSERT ON session_metadata");
    fixture.exec(&trigger, Vec::new()).await;
    let mut message = context("t2");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["session_unavailable"]);
    assert!(fixture.scalar::<bool>(EXISTS, &existing).await);
    let tombstones: i64 = fixture
        .scalar(
            "SELECT COUNT(*) FROM session_deletion_tombstones WHERE session_id = ?1",
            &existing,
        )
        .await;
    assert_eq!(tombstones, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn non_canonical_legacy_rows_never_starve_periodic_pruning() {
    let fixture = Fixture::open(LIMITS).await;
    fixture
        .exec(
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES ('not-a-ulid', ?1, ?2, '', 1, '', 0, 0, 100, 100)",
            vec![text(ROOM), text(USER)],
        )
        .await;
    let untrimmed = SessionId::generate().expect("session id").into_inner();
    fixture
        .exec(
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES (?1, ' room1 ', ?2, '', 2, '', 0, 0, 200, 200)",
            vec![text(&untrimmed), text(USER)],
        )
        .await;
    let valid = seed_unindexed(&fixture, 3, 300, false).await;
    let policy = PrunePolicy {
        max_count: 0,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 10).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &valid).await);
    assert!(fixture.scalar::<bool>(EXISTS, "not-a-ulid").await);
    assert!(fixture.scalar::<bool>(EXISTS, &untrimmed).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn overflow_limit_prefers_expired_shells_and_handles_tombstones_and_expired_pins() {
    let fixture = Fixture::open(LIMITS).await;
    let live_low = fixture.seed(1, "t1", "").await;
    let expired_pin = fixture.seed(2, "t2", "").await;
    let tombstoned = fixture.seed(3, "t3", "").await;
    let active = fixture.seed(4, "t4", "").await;
    let now = unix_ms(SystemTime::now());
    fixture
        .exec(
            LIVE_PART,
            vec![text(&live_low), Value::Integer(now + 60_000)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_catalog_index SET score = 10.0 WHERE session_id = ?1",
            vec![text(&live_low)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_metadata SET pinned = 1, pin_expires_at = ?1 WHERE session_id = ?2",
            vec![Value::Integer(now - 1_000), text(&expired_pin)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_catalog_index SET score = 50.0 WHERE session_id = ?1",
            vec![text(&expired_pin)],
        )
        .await;
    fixture.begin_deletion(&tombstoned).await;
    let policy = PrunePolicy {
        max_count: 2,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 1).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &expired_pin).await);
    assert!(fixture.scalar::<bool>(EXISTS, &live_low).await);
    assert!(fixture.scalar::<bool>(EXISTS, &tombstoned).await);
    assert!(fixture.scalar::<bool>(EXISTS, &active).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn expired_catalog_index_is_excluded_from_cap_and_cleaned_as_stale_unindexed() {
    let limits = Limits {
        max_count: 1,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let expired_idx = fixture.seed(1, "t1", "").await;
    let active = fixture.seed(2, "t2", "").await;
    fixture
        .exec(
            "UPDATE session_catalog_index SET expires_at = 1 WHERE session_id = ?1",
            vec![text(&expired_idx)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_metadata SET updated_at = 1000 WHERE session_id = ?1",
            vec![text(&expired_idx)],
        )
        .await;
    let policy = PrunePolicy {
        max_count: 0,
        stale_ttl: Duration::from_hours(24),
    };
    assert_eq!(run_prune(&fixture, policy, 10).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &expired_idx).await);
    assert!(fixture.scalar::<bool>(EXISTS, &active).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn periodic_prune_skips_busy_owner_and_prunes_idle_owner() {
    let fixture = Fixture::open(LIMITS).await;
    let busy = seed_unindexed(&fixture, 1, 1_000, false).await;
    let idle = SessionId::generate().expect("session id").into_inner();
    fixture
        .exec(
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES (?1, ?2, 'idle-user', '', 1, '', 0, 0, 1000, 1000)",
            vec![text(&idle), text(ROOM)],
        )
        .await;
    let policy = PrunePolicy {
        max_count: 20,
        stale_ttl: Duration::from_hours(24),
    };
    let pruned = fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            prune_sessions(tx, policy, 10, |_, user| user == USER)
        })
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    assert!(fixture.scalar::<bool>(EXISTS, &busy).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &idle).await);
    fixture.state.close().await;
}
