use std::sync::Arc;
use std::time::Duration;

use chatbot_provider::ai::TokenUsage;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use sqlitedb::rusqlite::{params, params_from_iter};
use tokio::time::Instant;
use workercontract::ExecutorSnapshot;

use super::super::memoryv2::ContextError;
use super::super::memoryv2::memtypes::{Role, Timestamp};
use super::super::{
    CompactionSettings, ConfigError, Exchange, MemoryOptions, MetadataRepo, PreGeneration,
    SessionError, Store, StoreError, reset_session_memory,
};
use super::fakes::{MODEL, Setup, StoreFixture, TestGuard, windows};
use super::{OWNER, ROOM, USER, hold_writer};
use chatbot_state::testsupport::{TempState, text};

fn exchange<'a>(sid: &'a str, turn: [&'a str; 2], key: &'a str) -> Exchange<'a> {
    Exchange {
        session_id: sid,
        room_id: ROOM,
        user_id: USER,
        prompt: turn[0],
        answer: turn[1],
        usage: TokenUsage::default(),
        model: "",
        idempotency_key: key,
        persona: None,
    }
}

async fn commit(store: &Store, exchange: &Exchange<'_>) -> Result<(), SessionError> {
    store
        .commit_turn(exchange, StoreFixture::deadline(), |_, _| Ok(()))
        .await
}

async fn append(
    fixture: &StoreFixture,
    sid: &str,
    turn: [&str; 2],
    key: &str,
) -> Result<(), SessionError> {
    commit(&fixture.store, &exchange(sid, turn, key)).await
}

async fn contents(fixture: &StoreFixture, sid: &str) -> Vec<(Role, String)> {
    let session = fixture.store.load(sid).await.expect("load session");
    assert!(
        session
            .turns
            .iter()
            .all(|turn| turn.created_at != Timestamp::default())
    );
    session
        .turns
        .into_iter()
        .map(|turn| (turn.role, turn.content))
        .collect()
}

fn pairs(contents: &[&str]) -> Vec<(Role, String)> {
    contents
        .iter()
        .enumerate()
        .map(|(index, content)| {
            let role = if index % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            (role, (*content).to_owned())
        })
        .collect()
}

async fn exists(fixture: &StoreFixture, statement: &'static str, args: Vec<Value>) -> bool {
    fixture
        .state
        .db
        .read(move |connection| {
            connection
                .query_row(statement, params_from_iter(args), |row| row.get(0))
                .map_err(|source| SessionError::sql(&source))
        })
        .await
        .expect("read existence")
}

async fn legacy_marker(fixture: &StoreFixture, sid: &str, key: &str) -> bool {
    let statement = "SELECT EXISTS(SELECT 1 FROM session_context_items WHERE session_id=?1 AND part='applied_exchanges' AND item_key=?2)";
    exists(fixture, statement, vec![text(sid), text(key)]).await
}

async fn recorded(fixture: &StoreFixture, key: &str) -> bool {
    let statement =
        "SELECT EXISTS(SELECT 1 FROM session_turn_applications WHERE canonical_message_id=?1)";
    exists(fixture, statement, vec![text(key)]).await
}

#[tokio::test]
async fn appended_pairs_load_in_order_and_stay_append_only() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    assert_eq!(
        append(&fixture, "session", ["p1", "a1"], "message:1").await,
        Ok(())
    );
    assert_eq!(
        append(&fixture, "session", ["p2", "a2"], "message:2").await,
        Ok(())
    );
    assert_eq!(
        contents(&fixture, "session").await,
        pairs(&["p1", "a1", "p2", "a2"])
    );
    assert_eq!(
        append(&fixture, "session", ["p3", "a3"], "message:3").await,
        Ok(())
    );
    let all = pairs(&["p1", "a1", "p2", "a2", "p3", "a3"]);
    assert_eq!(contents(&fixture, "session").await, all);
    fixture.close().await;
}

#[tokio::test]
async fn retried_key_appends_the_first_exchange_once_even_after_a_restart() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    assert_eq!(
        append(&fixture, "session", ["p1", "a1"], "message:1").await,
        Ok(())
    );
    let first = fixture.snapshot("session").await.recent_meta;
    let retried = append(&fixture, "session", ["changed", "changed"], " message:1 ").await;
    assert_eq!(retried, Ok(()));
    assert_eq!(fixture.snapshot("session").await.recent_meta, first);
    assert_eq!(
        append(&fixture, "session", ["p2", "a2"], " message:2 ").await,
        Ok(())
    );
    let store = Store::start(
        Arc::clone(&fixture.state.db),
        Duration::from_mins(1),
        restarted_options(),
    )
    .expect("restart store");
    let again = exchange("session", ["again", "again"], "message:2");
    assert_eq!(commit(&store, &again).await, Ok(()));
    assert_eq!(store.close(StoreFixture::deadline()).await, Ok(()));
    assert_eq!(
        contents(&fixture, "session").await,
        pairs(&["p1", "a1", "p2", "a2"])
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_counted_exchange_cannot_reappear_after_reset_and_restart() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    let original = exchange("session", ["old", "old"], "message:before-reset");
    assert_eq!(commit(&fixture.store, &original).await, Ok(()));
    fixture
        .state
        .db
        .write(WriteOptions::default(), |tx| {
            reset_session_memory(tx, "session")
        })
        .await
        .expect("reset");
    assert_eq!(fixture.store.close(StoreFixture::deadline()).await, Ok(()));
    fixture.state.db.close().await.expect("close");
    let reopened = Arc::new(fixture.state.reopen().await);
    let store = Store::start(
        Arc::clone(&reopened),
        Duration::from_mins(1),
        restarted_options(),
    )
    .expect("restart store");
    let fresh = exchange("session", ["new", "new"], "message:after-reset");
    for (turn, want) in [(original, 0), (fresh, 2)] {
        assert_eq!(commit(&store, &turn).await, Ok(()));
        let session = store.load("session").await.expect("load session");
        assert_eq!(session.turns.len(), want);
    }
    assert_eq!(store.close(StoreFixture::deadline()).await, Ok(()));
    reopened.close().await.expect("close reopened");
}

#[tokio::test]
async fn expired_recent_part_cannot_publish_phantom_turns() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    assert_eq!(
        append(&fixture, "session", ["", ""], "original").await,
        Ok(())
    );
    fixture
        .exec(
            "UPDATE session_context_parts SET expires_at=1 WHERE session_id=?1 AND part='recent'",
            vec![text("session")],
        )
        .await;
    assert!(matches!(
        fixture.store.load("session").await.map(drop),
        Err(StoreError::Storage(ContextError::Unsupported))
    ));
    assert_eq!(
        append(&fixture, "session", ["", ""], "second").await,
        Err(SessionError::Storage(ContextError::Unsupported))
    );
    assert!(recorded(&fixture, "original").await);
    assert!(!recorded(&fixture, "second").await);
    fixture.close().await;
}

#[tokio::test]
async fn failed_commit_reports_unknown_outcome_and_retry_applies_once() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    for statement in [
        "CREATE TABLE commit_probe_parent (id INTEGER PRIMARY KEY)",
        "CREATE TABLE commit_probe (parent_id INTEGER REFERENCES commit_probe_parent (id) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TRIGGER commit_probe_on_append AFTER INSERT ON session_context_items WHEN NEW.part = 'recent' BEGIN INSERT INTO commit_probe (parent_id) VALUES (1); END",
    ] {
        fixture.exec(statement, Vec::new()).await;
    }
    let turn = exchange("session", ["q", "a"], "commit-fails");
    let failed = commit(&fixture.store, &turn).await;
    assert!(
        matches!(
            failed,
            Err(SessionError::Storage(ContextError::CommitUnknown { .. }))
        ),
        "{failed:?}"
    );
    assert_eq!(contents(&fixture, "session").await, []);
    assert!(!recorded(&fixture, "commit-fails").await);
    fixture
        .exec("DROP TRIGGER commit_probe_on_append", Vec::new())
        .await;
    for _ in 0..2 {
        assert_eq!(commit(&fixture.store, &turn).await, Ok(()));
        assert_eq!(contents(&fixture, "session").await, pairs(&["q", "a"]));
    }
    fixture.close().await;
}

#[tokio::test]
async fn a_commit_waits_for_a_held_writer_until_its_deadline() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    let turn = exchange("session", ["q", "a"], "message:1");
    let held = hold_writer(&fixture.state.db).await;
    let deadline = Instant::now() + Duration::from_millis(100);
    let expired = fixture
        .store
        .commit_turn(&turn, deadline, |_, _| Ok(()))
        .await;
    assert_eq!(expired, Err(SessionError::Storage(ContextError::Expired)));
    held.release().await;
    assert_eq!(contents(&fixture, "session").await, []);
    assert_eq!(commit(&fixture.store, &turn).await, Ok(()));
    assert_eq!(contents(&fixture, "session").await, pairs(&["q", "a"]));
    fixture.close().await;
}

fn restarted_options() -> MemoryOptions {
    options(
        Setup::default().compaction,
        [MODEL, ""],
        Duration::from_secs(5),
    )
}

#[tokio::test]
async fn committed_turns_trim_their_identity_and_reject_blank_keys() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    let turn = [" 질문 미리보기 ", "답변"];
    for (sid, key) in [
        ("session", "message:1"),
        (" session ", " message:1 "),
        ("session", "message:2"),
    ] {
        let committed = append(&fixture, sid, turn, key).await;
        assert_eq!(committed, Ok(()), "{sid:?} {key:?}");
    }
    for (sid, key) in [("session", ""), ("session", " "), ("missing", " ")] {
        assert_eq!(
            append(&fixture, sid, turn, key).await,
            Err(SessionError::IdentityRequired)
        );
    }
    let counted = MetadataRepo::new(Arc::clone(&fixture.state.db))
        .get_by_seq(OWNER, 1)
        .await
        .expect("metadata");
    assert_eq!(
        (counted.turn_count, counted.preview.as_str()),
        (2, "질문 미리보기")
    );
    fixture.close().await;
}

async fn seed_legacy_marker(fixture: &StoreFixture, sid: &str, key: &str) {
    fixture
        .exec(
            "INSERT INTO session_context_parts(session_id,part) VALUES (?1,'applied_exchanges') ON CONFLICT DO NOTHING",
            vec![text(sid)],
        )
        .await;
    fixture
        .exec(
            "INSERT INTO session_context_items(session_id,part,item_key) VALUES (?1,'applied_exchanges',?2)",
            vec![text(sid), text(key)],
        )
        .await;
}

#[tokio::test]
async fn a_legacy_marker_blocks_its_exchange_and_only_that_marker_is_retired() {
    let fixture = StoreFixture::open(Setup::default()).await;
    for sid in ["session-a", "session-b"] {
        fixture.seed_owner(sid).await;
        seed_legacy_marker(&fixture, sid, "message:shared").await;
    }
    seed_legacy_marker(&fixture, "session-a", "message:other").await;
    for _ in 0..2 {
        assert_eq!(
            append(&fixture, "session-a", ["q", "a"], "message:shared").await,
            Ok(())
        );
        assert_eq!(contents(&fixture, "session-a").await, []);
    }
    let markers = [
        legacy_marker(&fixture, "session-a", "message:shared").await,
        legacy_marker(&fixture, "session-a", "message:other").await,
        legacy_marker(&fixture, "session-b", "message:shared").await,
    ];
    assert_eq!(markers, [false, true, true]);
    let counted = MetadataRepo::new(Arc::clone(&fixture.state.db))
        .get_by_seq(OWNER, 1)
        .await
        .expect("metadata");
    assert_eq!(counted.turn_count, 1);
    fixture.close().await;
}

#[tokio::test]
async fn blank_session_ids_are_rejected_by_every_entry_point() {
    let fixture = StoreFixture::open(Setup::default()).await;
    fixture.seed_owner("session").await;
    assert_eq!(
        append(&fixture, "session", ["p1", "a1"], "message:1").await,
        Ok(())
    );
    let store = &fixture.store;
    for sid in ["", "  "] {
        let request = PreGeneration {
            revision: None,
            session_id: sid,
            model: "",
            input_tokens: 1,
            require_budget: false,
        };
        let rejected = [
            store.load(sid).await.map(drop),
            store.compact_before_generation(request).await.map(drop),
        ];
        assert!(
            matches!(
                rejected,
                [
                    Err(StoreError::SessionIdRequired),
                    Err(StoreError::SessionIdRequired)
                ]
            ),
            "{rejected:?}"
        );
        assert_eq!(
            append(&fixture, sid, ["p", "a"], "message:empty").await,
            Err(SessionError::IdentityRequired)
        );
    }
    assert!(!recorded(&fixture, "message:empty").await);
    assert_eq!(contents(&fixture, "session").await.len(), 2);
    fixture.close().await;
}

#[tokio::test]
async fn append_indexes_the_session_under_its_owner() {
    let fixture = StoreFixture::open(Setup::default()).await;
    let sid = "01JQZ0R8V5N2QX8T4WYK3ZB7HD";
    fixture.seed_owner(sid).await;
    assert_eq!(
        append(&fixture, sid, ["질문", "답변"], "idem-managed").await,
        Ok(())
    );
    let indexed: String = fixture
        .state
        .db
        .read(|connection| {
            connection
                .query_row(
                    "SELECT session_id FROM session_catalog_index WHERE room_id=?1 AND user_id=?2",
                    params![ROOM, USER],
                    |row| row.get(0),
                )
                .map_err(|source| SessionError::sql(&source))
        })
        .await
        .expect("read index");
    assert_eq!(indexed, sid);
    fixture.close().await;
}

#[tokio::test]
async fn append_records_the_completion_model_or_the_default() {
    let setup = Setup {
        generator: false,
        default_model: "gpt-5.4",
        ..Setup::default()
    };
    let fixture = StoreFixture::open(setup).await;
    fixture.seed_owner("session").await;
    let mut usage = exchange("session", ["질문", "답변"], "append-usage");
    usage.model = " gpt-5.5 ";
    usage.usage.input = 1234;
    assert_eq!(commit(&fixture.store, &usage).await, Ok(()));
    let first = fixture.snapshot("session").await.recent_meta;
    assert_eq!(
        (first.last_model.as_str(), first.last_request_input_tokens),
        ("gpt-5.5", 1234)
    );
    assert_eq!(
        append(&fixture, "session", ["q", "a"], "append-default").await,
        Ok(())
    );
    assert_eq!(
        fixture.snapshot("session").await.recent_meta.last_model,
        "gpt-5.4"
    );
    fixture.close().await;
}

#[tokio::test]
async fn idle_checks_read_only_the_recent_meta() {
    let fixture = StoreFixture::open(Setup::default()).await;
    let sid = "sid-no-bundle-read";
    fixture.seed(sid, 5000).await;
    fixture
        .exec("UPDATE session_context_items SET body='not-json' WHERE session_id=?1 AND part='recent' AND ordinal=1", vec![text(sid)])
        .await;
    assert_eq!(
        append(&fixture, sid, ["질문", "답변"], "message:1").await,
        Ok(())
    );
    fixture.idle(sid).await;
    let shared = &fixture.store.shared;
    assert!(matches!(
        shared.maybe_compact(sid, StoreFixture::deadline()).await,
        Ok(false)
    ));
    let request = PreGeneration {
        revision: None,
        session_id: sid,
        model: MODEL,
        input_tokens: 5000,
        require_budget: false,
    };
    assert!(matches!(
        fixture.store.compact_before_generation(request).await,
        Ok(false)
    ));
    assert_eq!(fixture.generator.calls(), 0);
    assert!(fixture.store.load(sid).await.is_err());
    fixture.close().await;
}

fn options(
    compaction: CompactionSettings,
    models: [&str; 2],
    patch_timeout: Duration,
) -> MemoryOptions {
    MemoryOptions {
        generator: None,
        patch_model: models[1].to_owned(),
        default_model: models[0].to_owned(),
        patch_timeout,
        guard: Arc::new(TestGuard::default()),
        context_windows: windows(&[], None),
        compaction,
    }
}

fn start_error(state: &TempState, options: MemoryOptions) -> Option<String> {
    Store::start(Arc::clone(&state.db), Duration::from_mins(1), options)
        .err()
        .map(|error: ConfigError| error.to_string())
}

const TIMEOUTS: &str = "memoryv2 patch and compaction timeouts must be positive";
const NO_MODEL: &str = "memoryv2 default model is required";
const QUEUE_AGE: &str =
    "configure compaction worker pool: compaction max queue age must be positive";
const WORKERS: &str = "configure compaction worker pool: workers must be in 1..4096";
const QUEUE: &str = "configure compaction worker pool: queue size must be in 1..1048576";

type Case = (
    CompactionSettings,
    [&'static str; 2],
    Duration,
    &'static str,
);

fn invalid_configurations() -> Vec<Case> {
    let valid = Setup::default().compaction;
    let second = Duration::from_secs(1);
    let with = |edit: fn(&mut CompactionSettings)| {
        let mut pool = valid;
        edit(&mut pool);
        pool
    };
    vec![
        (valid, [MODEL, ""], Duration::ZERO, TIMEOUTS),
        (
            with(|p| p.job_timeout = Duration::ZERO),
            [MODEL, ""],
            second,
            TIMEOUTS,
        ),
        (valid, ["", ""], second, NO_MODEL),
        (valid, [" ", "\t"], second, NO_MODEL),
        (
            with(|p| p.max_queue_age = Duration::ZERO),
            [MODEL, ""],
            second,
            QUEUE_AGE,
        ),
        (with(|p| p.workers = 0), [MODEL, ""], second, WORKERS),
        (with(|p| p.workers = 4097), [MODEL, ""], second, WORKERS),
        (
            with(|p| p.queue_size = 0),
            ["", "patch-model"],
            second,
            QUEUE,
        ),
        (
            with(|p| p.queue_size = 1_048_577),
            ["", "patch-model"],
            second,
            QUEUE,
        ),
    ]
}

#[tokio::test]
async fn configuration_rejects_missing_timeouts_models_and_pool_bounds() {
    let state = TempState::open().await;
    for (pool, models, patch_timeout, want) in invalid_configurations() {
        let rejected = start_error(&state, options(pool, models, patch_timeout));
        assert_eq!(rejected.as_deref(), Some(want));
    }
    state.close().await;
}

#[tokio::test]
async fn a_fresh_pool_reports_its_workers_and_an_empty_queue() {
    let fixture = StoreFixture::open(Setup::default()).await;
    let executor = fixture.store.executor_snapshot();
    let want = ExecutorSnapshot {
        running_workers: 1,
        ..ExecutorSnapshot::default()
    };
    assert_eq!(executor, want);
    let queue = format!("{:?}", fixture.store.queue_snapshot());
    assert!(
        queue.contains("depth: 0, oldest_queued_age_ms: 0"),
        "{queue}"
    );
    assert_eq!(
        fixture.store.totals(),
        workercontract::WorkerTotals::default()
    );
    fixture.close().await;
}
