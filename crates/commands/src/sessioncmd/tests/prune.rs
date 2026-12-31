use std::assert_matches;
use std::time::{Duration, SystemTime};

use chatbot_quota::usage::{Answer, Content, Reply, Tokens};
use chatbot_session::{SessionId, SessionMetadata, SessionOwner};
use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::text;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use super::delete::stage;
use super::{Fixture, LIMITS, ROOM, USER, context, fail_trigger};
use crate::sessioncmd::{
    Error, Limits, PruneLimits, PrunePlan, PrunePolicy, prune_sessions, submission,
};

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
    let Some(plan) = plan_prune(fixture, policy, limit).await else {
        return 0;
    };
    apply_prune(fixture, plan, limit, |_, _| false).await
}

fn single_write(total: usize) -> PruneLimits {
    PruneLimits {
        total,
        per_write: std::num::NonZeroUsize::MAX,
    }
}

async fn plan_prune(fixture: &Fixture, policy: PrunePolicy, limit: usize) -> Option<PrunePlan> {
    fixture
        .state
        .db
        .read(move |connection| policy.plan(connection, single_write(limit), |_, _| false))
        .await
        .expect("select candidates")
        .pop()
}

async fn apply_prune(
    fixture: &Fixture,
    plan: PrunePlan,
    limit: usize,
    skip: impl Fn(&str, &str) -> bool + Send + 'static,
) -> usize {
    fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            prune_sessions(tx, plan, limit, skip)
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

fn reply_for_thread(session_id: &str, thread_id: &str) -> Reply {
    Reply {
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
    }
}

async fn stage_for_thread(fixture: &Fixture, session_id: &str, thread_id: &str) {
    let reply = reply_for_thread(session_id, thread_id);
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
async fn only_staging_the_first_answer_prunes_and_publishes_the_selection() {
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
        .expect("plan selection");
    assert_eq!(fixture.metadata_rows().await, 4);
    assert_eq!(fixture.active().await.as_deref(), Some(seeded[3].as_str()));
    let plan = next.session_plan.clone().expect("planned session");
    let submission = submission(plan, reply_for_thread(&next.active_session_id, "root-5"));
    fixture
        .controller
        .stores
        .replies
        .stage_reply(submission, WriteOptions::default())
        .await
        .expect("publish with answer");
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
    assert_eq!(
        fixture.active().await.as_deref(),
        Some(next.active_session_id.as_str())
    );
    assert_pending_blocks_eviction(&fixture).await;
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
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES (?1, ?2, 'idle-user', '', 1, '', 0, 0, 2000, 2000)",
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
            prune_sessions(tx, policy, 1, |_, user| user == USER)
        })
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    assert!(fixture.scalar::<bool>(EXISTS, &busy).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &idle).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn planned_eviction_rechecks_pins_and_rolls_back_when_the_usage_write_fails() {
    for pin in [false, true] {
        let fixture = Fixture::open(Limits {
            max_count: 1,
            ..LIMITS
        })
        .await;
        let original = fixture.seed(1, "original", "first").await;
        let mut next = context("new");
        fixture
            .controller
            .resolve_question_session(&mut next)
            .await
            .expect("prepare");
        interrupt_publication(&fixture, pin).await;
        let reply = reply_for_thread(&next.active_session_id, "new");
        let key = reply.canonical_message_id.clone();
        let submission = submission(next.session_plan.expect("selection"), reply);
        let replies = &fixture.controller.stores.replies;
        assert!(
            replies
                .stage_reply(submission, WriteOptions::default())
                .await
                .is_err()
        );
        assert!(replies.load_reply(&key).await.expect("lookup").is_none());
        assert_eq!(fixture.metadata_rows().await, 1);
        assert_eq!(fixture.active().await, Some(original.clone()));
        assert!(fixture.scalar::<bool>(EXISTS, &original).await);
        assert!(
            !fixture
                .scalar::<bool>(EXISTS, &next.active_session_id)
                .await
        );
        assert!(
            !fixture
                .scalar::<bool>(
                    "SELECT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id=?1)",
                    &original
                )
                .await
        );
        fixture.state.close().await;
    }
}

#[tokio::test]
async fn restaging_never_changes_the_active_session_or_repeats_eviction() {
    let fixture = Fixture::open(LIMITS).await;
    let selected = fixture.seed(1, "first", "first").await;
    let mut next = context("first");
    let current = fixture.seed(2, "second", "second").await;
    fixture
        .controller
        .resolve_question_session(&mut next)
        .await
        .expect("select");
    assert_eq!(next.active_session_id, selected);
    assert_eq!(fixture.active().await, Some(current.clone()));
    let mut reply = reply_for_thread(&selected, "first");
    let originals = &fixture.controller.stores.replies;
    originals
        .stage_reply(reply.clone(), WriteOptions::default())
        .await
        .expect("stage");
    reply.reply_text = "unexpected replacement".into();
    let submission = submission(next.session_plan.expect("selection"), reply);
    let stored = originals
        .stage_reply(submission, WriteOptions::default())
        .await
        .expect("duplicate");
    assert_eq!(stored.reply.reply_text, "private answer");
    assert_eq!(fixture.active().await, Some(current));
    fixture.state.close().await;
}

async fn assert_pending_blocks_eviction(fixture: &Fixture) {
    let mut blocked = context("");
    blocked.chat_log_id = "root-6".to_owned();
    let error = fixture
        .controller
        .resolve_question_session(&mut blocked)
        .await
        .expect_err("pending replies block eviction");
    assert_matches!(error, Error::MaxCount(2), "{error}");
    assert_eq!(fixture.metadata_rows().await, 2);
}

async fn interrupt_publication(fixture: &Fixture, pin: bool) {
    if pin {
        let active = fixture.active().await.expect("active");
        fixture
            .controller
            .stores
            .catalog
            .pin_session(&active, None)
            .await
            .expect("concurrent pin outside command");
    } else {
        fixture
            .exec(
                &fail_trigger("reject_usage", "BEFORE INSERT ON ai_usage_ledger"),
                vec![],
            )
            .await;
    }
}

#[tokio::test]
async fn a_busy_owners_overflow_does_not_consume_the_deletion_limit() {
    let fixture = Fixture::open(LIMITS).await;
    let owner = SessionOwner::new(ROOM, USER);
    let busy = seed_for(&fixture, owner, 1).await;
    seed_for(&fixture, owner, 2).await;
    let idle = SessionOwner::new(ROOM, "idle");
    let old = seed_for(&fixture, idle, 1).await;
    let active = seed_for(&fixture, idle, 2).await;
    fixture
        .exec(
            "UPDATE session_catalog_index SET score=1 WHERE session_id=?1",
            vec![text(&busy)],
        )
        .await;
    let policy = PrunePolicy {
        max_count: 1,
        stale_ttl: Duration::from_hours(24),
    };
    let changed = fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            prune_sessions(tx, policy, 1, |_, user| user == USER)
        })
        .await
        .expect("prune");
    assert_eq!(changed, 1);
    assert!(fixture.scalar::<bool>(EXISTS, &busy).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &old).await);
    assert!(fixture.scalar::<bool>(EXISTS, &active).await);
    fixture.state.close().await;
}

const RETENTION: PrunePolicy = PrunePolicy {
    max_count: 2,
    stale_ttl: Duration::from_hours(24),
};

#[tokio::test]
async fn pruning_reranks_all_owner_sessions_without_substituting_an_unplanned_victim() {
    let fixture = Fixture::open(LIMITS).await;
    let owner = SessionOwner::new(ROOM, USER);
    let first = seed_for(&fixture, owner, 1).await;
    let second = seed_for(&fixture, owner, 2).await;
    let current = seed_for(&fixture, owner, 3).await;
    fixture
        .exec(
            "UPDATE session_catalog_index SET score=1 WHERE session_id=?1",
            vec![text(&first)],
        )
        .await;
    let plan = plan_prune(&fixture, RETENTION, 1).await.expect("overflow");
    fixture
        .exec(
            "UPDATE session_catalog_index SET score=9223372036854775807 WHERE session_id=?1",
            vec![text(&first)],
        )
        .await;
    assert_eq!(apply_prune(&fixture, plan, 1, |_, _| false).await, 0);
    assert_eq!(fixture.metadata_rows().await, 3);
    assert_eq!(run_prune(&fixture, RETENTION, 1).await, 1);
    assert!(fixture.scalar::<bool>(EXISTS, &first).await);
    assert!(!fixture.scalar::<bool>(EXISTS, &second).await);
    assert!(fixture.scalar::<bool>(EXISTS, &current).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn pruning_respects_newly_pinned_updated_reactivated_and_busy_rows() {
    let fixture = Fixture::open(LIMITS).await;
    let pinned = seed_unindexed(&fixture, 1, 1000, false).await;
    let touched = seed_unindexed(&fixture, 2, 1000, false).await;
    let active = seed_unindexed(&fixture, 3, 1000, false).await;
    let idle = seed_unindexed(&fixture, 4, 1000, false).await;
    let plan = plan_prune(&fixture, RETENTION, 4).await.expect("stale");
    assert_eq!(
        apply_prune(&fixture, plan, 4, |_, user| user == USER).await,
        0
    );
    let plan = plan_prune(&fixture, RETENTION, 4)
        .await
        .expect("still stale");
    fixture
        .controller
        .stores
        .catalog
        .pin_session(&pinned, None)
        .await
        .expect("pin");
    fixture
        .exec(
            "UPDATE session_metadata SET updated_at=?2 WHERE session_id=?1",
            vec![text(&touched), Value::Integer(unix_ms(SystemTime::now()))],
        )
        .await;
    fixture
        .controller
        .stores
        .catalog
        .set_active_session(SessionOwner::new(ROOM, USER), &active, None)
        .await
        .expect("reactivate");
    assert_eq!(apply_prune(&fixture, plan, 4, |_, _| false).await, 1);
    assert!(!fixture.scalar::<bool>(EXISTS, &idle).await);
    assert_eq!(fixture.metadata_rows().await, 3);
    assert!(plan_prune(&fixture, RETENTION, 4).await.is_none());
    fixture.state.close().await;
}

#[tokio::test]
async fn a_full_page_of_locked_sessions_cannot_hide_an_idle_owner() {
    let fixture = Fixture::open(LIMITS).await;
    fixture
        .exec(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<140)
         INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at)
         SELECT printf('%026d',n),?1,?2,n,n,n FROM ids",
            vec![text(ROOM), text(USER)],
        )
        .await;
    let idle = SessionId::generate().expect("id").into_inner();
    fixture
        .exec(
            "INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at)
         VALUES(?1, ?2, 'idle', 1, 141, 141)",
            vec![text(&idle), text(ROOM)],
        )
        .await;
    let selected = fixture
        .state
        .db
        .read(move |conn| RETENTION.plan(conn, single_write(1), |_, user| user == USER))
        .await
        .expect("scan")
        .pop()
        .expect("idle owner");
    assert_eq!(
        apply_prune(&fixture, selected, 1, |_, user| user == USER).await,
        1
    );
    assert!(!fixture.scalar::<bool>(EXISTS, &idle).await);
    assert_eq!(fixture.metadata_rows().await, 140);
    fixture.state.close().await;
}

#[tokio::test]
async fn a_pin_between_batches_protects_the_last_planned_session_without_replacement() {
    let fixture = Fixture::open(LIMITS).await;
    let owner = SessionOwner::new(ROOM, USER);
    let mut ids = Vec::new();
    for seq in 1..=19 {
        ids.push(seed_for(&fixture, owner, seq).await);
    }
    fixture.exec("UPDATE session_catalog_index SET score=(SELECT seq FROM session_metadata AS m WHERE m.session_id=session_catalog_index.session_id)",vec![]).await;
    let limits = PruneLimits {
        total: 512,
        per_write: std::num::NonZeroUsize::new(16).expect("batch"),
    };
    let plans = fixture
        .state
        .db
        .read(move |conn| RETENTION.plan(conn, limits, |_, _| false))
        .await
        .expect("plan");
    assert_eq!(plans.len(), 2);
    let mut plans = plans.into_iter();
    assert_eq!(
        apply_prune(&fixture, plans.next().expect("first"), 16, |_, _| false).await,
        16
    );
    fixture
        .controller
        .stores
        .catalog
        .pin_session(&ids[16], None)
        .await
        .expect("pin");
    assert_eq!(
        apply_prune(&fixture, plans.next().expect("last"), 16, |_, _| false).await,
        0
    );
    assert_eq!(fixture.metadata_rows().await, 3);
    for id in &ids[16..] {
        assert!(fixture.scalar::<bool>(EXISTS, id).await);
    }
    fixture.state.close().await;
}
