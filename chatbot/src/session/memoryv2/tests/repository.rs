use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;
use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use super::super::memtypes::{
    CanonicalState, GoalField, Patch, RecentMeta, RequestUsage, Snapshot,
};
use super::super::{
    AppendParams, CommitParams, CompactedBatch, ContextError, Repository, encode, prune_expired,
};
use crate::session::tests::hold_writer;
use crate::storage::statedb::{StateDb, unix_ms};
use crate::tests::support::{TempState, text};

const SID: &str = "01JQZ0R8V5N2QX8T4WYK3ZB7HD";
const ROOM: &str = "room-1";
const USER: &str = "user-1";
const PARTS: [&str; 6] = [
    "state",
    "meta",
    "recent",
    "recent_meta",
    "segments",
    "applied_exchanges",
];

struct Fixture {
    state: TempState,
    repo: Repository,
}

impl Fixture {
    async fn open() -> Self {
        let state = TempState::open().await;
        state
            .exec(
                "INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at) VALUES(?1,?2,?3,1,0,0)",
                vec![text(SID), text(ROOM), text(USER)],
            )
            .await
            .expect("seed session owner");
        let repo = Repository::new(Arc::clone(&state.db), 0);
        Self { state, repo }
    }

    fn reopened(&self) -> Repository {
        Repository::new(Arc::clone(&self.state.db), 0)
    }

    async fn exec(&self, statement: &str, args: Vec<Value>) {
        self.state
            .exec(statement, args)
            .await
            .expect("run fixture statement");
    }

    async fn append(&self, params: AppendParams) -> Result<bool, ContextError> {
        self.repo.append_exchange(params, None).await
    }

    async fn snapshot(&self) -> Snapshot {
        self.repo.load(SID).await.expect("load snapshot")
    }

    async fn contents(&self) -> Vec<String> {
        self.snapshot()
            .await
            .recent
            .into_iter()
            .map(|turn| turn.content)
            .collect()
    }

    async fn ttl_ms(&self, part: &'static str) -> Option<i64> {
        let now = unix_ms(SystemTime::now());
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(
                        "SELECT expires_at-?3 FROM session_context_parts WHERE session_id=?1 AND part=?2",
                        params![SID, part, now],
                        |row| row.get(0),
                    )
                    .map_err(|source| ContextError::sql(&source))
            })
            .await
            .expect("read part expiry")
    }

    async fn count(&self, statement: &'static str) -> i64 {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(statement, [], |row| row.get(0))
                    .map_err(|source| ContextError::sql(&source))
            })
            .await
            .expect("count rows")
    }

    async fn set_pinned(&self, pinned: bool) {
        let flag = Value::Integer(i64::from(pinned));
        self.exec(
            "UPDATE session_metadata SET pinned=?2 WHERE session_id=?1",
            vec![text(SID), flag],
        )
        .await;
    }

    async fn set_expiry(&self, offset_ms: Option<i64>) {
        let at = offset_ms.map_or(Value::Null, ms_from_now);
        self.exec(
            "UPDATE session_context_parts SET expires_at=?2 WHERE session_id=?1",
            vec![text(SID), at],
        )
        .await;
    }

    async fn close(self) {
        drop(self.repo);
        self.state.close().await;
    }
}

fn exchange(key: &str, prompt: &str, answer: &str) -> AppendParams {
    AppendParams {
        sid: SID.into(),
        room_id: ROOM.into(),
        user_id: USER.into(),
        idempotency_key: key.into(),
        prompt: prompt.into(),
        answer: answer.into(),
        usage: RequestUsage::default(),
        model: "gpt-5.4".into(),
        ttl_seconds: 120,
        persona: None,
    }
}

fn ms_from_now(offset_ms: i64) -> Value {
    Value::Integer(unix_ms(SystemTime::now()) + offset_ms)
}

fn counters(meta: &RecentMeta) -> (i64, i64) {
    (meta.turn_seq, meta.exchange_seq)
}

fn commit_params(snapshot: &Snapshot, to_index: usize, state: &CanonicalState) -> CommitParams {
    let prefix = &snapshot.recent[..=to_index];
    let (first, last) = (&prefix[0], &prefix[to_index]);
    CommitParams {
        sid: SID.into(),
        new_state_json: encode(state).expect("encode state"),
        state_hash: "hash-1".into(),
        next_summary_version: 1,
        next_segment_seq: 1,
        batch_turns: i64::try_from(prefix.len()).expect("prefix length"),
        batch_exchanges: last.exchange_id - first.exchange_id + 1,
        compacted_replay_tokens: prefix.iter().map(|turn| turn.replay_tokens_est).sum(),
        expected_first_raw_json: encode(first).expect("encode first turn"),
        expected_last_raw_json: encode(last).expect("encode last turn"),
        from_turn_id: first.turn_id,
        to_turn_id: last.turn_id,
        from_exchange_id: first.exchange_id,
        to_exchange_id: last.exchange_id,
        patch_json: r#"{"patch_schema_version":1}"#.into(),
        segment_summary: "segment".into(),
        ttl_seconds: 120,
        segments_max_len: 16,
    }
}

fn base_state() -> CanonicalState {
    CanonicalState {
        schema_version: 1,
        ..CanonicalState::default()
    }
}

#[tokio::test]
async fn duplicate_key_is_skipped_and_survives_a_repository_restart() {
    let fixture = Fixture::open().await;
    assert_eq!(
        fixture
            .append(exchange("message:1", "첫 질문", "첫 답변"))
            .await,
        Ok(true)
    );
    let first = fixture
        .repo
        .load_recent_meta(SID)
        .await
        .expect("first meta");
    assert_eq!(
        fixture
            .append(exchange("message:1", "중복 질문", "중복 답변"))
            .await,
        Ok(false)
    );
    let duplicate = fixture
        .repo
        .load_recent_meta(SID)
        .await
        .expect("duplicate meta");
    assert_eq!(
        (counters(&duplicate), duplicate.updated_at),
        (counters(&first), first.updated_at)
    );
    assert_eq!(
        fixture
            .append(exchange(" message:2 ", "둘째 질문", "둘째 답변"))
            .await,
        Ok(true)
    );
    let restarted = fixture.reopened();
    assert_eq!(
        restarted
            .append_exchange(exchange("message:2", "x", "y"), None)
            .await,
        Ok(false)
    );
    assert_eq!(
        fixture.contents().await,
        ["첫 질문", "첫 답변", "둘째 질문", "둘째 답변"]
    );
    fixture.close().await;
}

#[tokio::test]
async fn append_rejects_a_foreign_owner_an_orphan_recent_part_and_a_tombstone() {
    let fixture = Fixture::open().await;
    let mut foreign = exchange("test", "", "");
    foreign.user_id = "other".into();
    assert_eq!(fixture.append(foreign).await, Err(ContextError::Owner));
    fixture
        .exec(
            "INSERT INTO session_context_parts(session_id,part,expires_at) VALUES(?1,'recent',?2)",
            vec![text(SID), ms_from_now(60_000)],
        )
        .await;
    let orphan = encode(&super::turn(1, 1, 0)).expect("encode orphan");
    fixture
        .exec(
            "INSERT INTO session_context_items(session_id,part,item_key,ordinal,body) VALUES(?1,'recent','1',1,?2)",
            vec![text(SID), text(&orphan)],
        )
        .await;
    let before = fixture.ttl_ms("recent").await.expect("orphan expiry");
    assert_eq!(
        fixture.append(exchange("test", "", "")).await,
        Err(ContextError::Unsupported)
    );
    assert_eq!(fixture.repo.load(SID).await, Err(ContextError::Unsupported));
    assert!(fixture.ttl_ms("recent").await.expect("orphan expiry") <= before);
    fixture
        .exec(
            "INSERT INTO session_deletion_tombstones(session_id,deleted_at) VALUES(?1,0)",
            vec![text(SID)],
        )
        .await;
    assert_eq!(
        fixture.append(exchange("test", "", "")).await,
        Err(ContextError::Owner)
    );
    fixture.close().await;
}

#[tokio::test]
async fn expired_recent_part_cannot_publish_phantom_turns() {
    let fixture = Fixture::open().await;
    let mut first = exchange("original", "", "");
    first.ttl_seconds = 60;
    assert_eq!(fixture.append(first).await, Ok(true));
    fixture
        .exec(
            "UPDATE session_context_parts SET expires_at=?2 WHERE session_id=?1 AND part='recent'",
            vec![text(SID), ms_from_now(0)],
        )
        .await;
    assert_eq!(fixture.repo.load(SID).await, Err(ContextError::Unsupported));
    assert_eq!(
        fixture.append(exchange("second", "", "")).await,
        Err(ContextError::Unsupported)
    );
    let receipts = fixture
        .count("SELECT count(*) FROM session_context_items WHERE part='applied_exchanges' AND item_key='second'")
        .await;
    assert_eq!(receipts, 0);
    fixture.close().await;
}

#[tokio::test]
async fn failed_catalog_write_rolls_back_and_reports_no_content() {
    let fixture = Fixture::open().await;
    fixture
        .exec(
            "CREATE TRIGGER reject_activity BEFORE INSERT ON session_catalog_index BEGIN SELECT RAISE(ABORT, 'reject activity'); END",
            Vec::new(),
        )
        .await;
    let failure = fixture
        .append(exchange(
            "PRIVATE-MARKER",
            "PRIVATE-CONTENT",
            "PRIVATE-ANSWER",
        ))
        .await
        .expect_err("catalog trigger must abort the append");
    let rendered = format!("{failure} {failure:?}");
    assert!(
        !rendered.contains(SID) && !rendered.contains("PRIVATE-"),
        "{rendered}"
    );
    let rolled_back = fixture.snapshot().await;
    assert_eq!(
        (rolled_back.recent.len(), rolled_back.recent_meta.turn_seq),
        (0, 0)
    );
    fixture
        .exec("DROP TRIGGER reject_activity", Vec::new())
        .await;
    let retry = fixture.reopened();
    let applied = retry
        .append_exchange(
            exchange("PRIVATE-MARKER", "PRIVATE-CONTENT", "PRIVATE-ANSWER"),
            None,
        )
        .await;
    assert_eq!(
        (applied, fixture.snapshot().await.recent.len()),
        (Ok(true), 2)
    );
    fixture.close().await;
}

#[tokio::test]
async fn failed_commit_reports_unknown_outcome_and_retry_applies_once() {
    let fixture = Fixture::open().await;
    for statement in [
        "CREATE TABLE commit_probe_parent (id INTEGER PRIMARY KEY)",
        "CREATE TABLE commit_probe (parent_id INTEGER REFERENCES commit_probe_parent (id) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TRIGGER commit_probe_on_append AFTER INSERT ON session_context_items WHEN NEW.part = 'recent' BEGIN INSERT INTO commit_probe (parent_id) VALUES (1); END",
    ] {
        fixture.exec(statement, Vec::new()).await;
    }
    let failed = fixture.append(exchange("commit-fails", "q", "a")).await;
    assert!(
        matches!(failed, Err(ContextError::CommitUnknown { .. })),
        "{failed:?}"
    );
    assert_eq!(fixture.snapshot().await.recent.len(), 0);
    fixture
        .exec("DROP TRIGGER commit_probe_on_append", Vec::new())
        .await;
    let first = fixture.append(exchange("commit-fails", "q", "a")).await;
    let second = fixture.append(exchange("commit-fails", "q", "a")).await;
    assert_eq!(
        (first, second, fixture.snapshot().await.recent.len()),
        (Ok(true), Ok(false), 2)
    );
    fixture.close().await;
}

#[tokio::test]
async fn append_updates_recent_meta_without_trimming() {
    let fixture = Fixture::open().await;
    let mut first = exchange("", "첫 질문", "첫 답변");
    first.usage = RequestUsage {
        input_tokens: 111,
        output_tokens: 22,
        cached_input: 7,
        ..RequestUsage::default()
    };
    assert_eq!(fixture.append(first).await, Ok(true));
    let meta = fixture
        .repo
        .load_recent_meta(SID)
        .await
        .expect("first meta");
    assert_eq!(counters(&meta), (2, 1));
    let mut second = exchange("", "둘 질문", "둘 답변");
    second.usage = RequestUsage {
        input_tokens: 222,
        output_tokens: 33,
        cached_input: 8,
        ..RequestUsage::default()
    };
    assert_eq!(fixture.append(second).await, Ok(true));
    let snapshot = fixture.snapshot().await;
    let meta = &snapshot.recent_meta;
    assert_eq!(
        (
            meta.recent_turns_exact,
            meta.recent_exchanges_exact,
            meta.last_request_input_tokens
        ),
        (4, 2, 222)
    );
    assert_eq!(
        (
            meta.last_request_output_tokens,
            meta.last_request_cached_input_tokens
        ),
        (33, 8)
    );
    assert!(!meta.updated_at.is_zero());
    assert_eq!(
        fixture.contents().await,
        ["첫 질문", "첫 답변", "둘 질문", "둘 답변"]
    );
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_appends_for_one_session_serialize_without_loss() {
    const APPENDERS: i64 = 8;
    let fixture = Fixture::open().await;
    let tasks: Vec<_> = (0..APPENDERS)
        .map(|index| {
            let repo = fixture.reopened();
            tokio::spawn(async move {
                let params = exchange(
                    &format!("message:{index}"),
                    &format!("질문-{index:02}"),
                    &format!("답변-{index:02}"),
                );
                repo.append_exchange(params, None).await
            })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.expect("append task"), Ok(true));
    }
    let snapshot = fixture.snapshot().await;
    let turn_ids: Vec<i64> = snapshot.recent.iter().map(|turn| turn.turn_id).collect();
    let mut per_exchange = BTreeMap::new();
    for turn in &snapshot.recent {
        *per_exchange.entry(turn.exchange_id).or_insert(0) += 1;
    }
    assert_eq!(turn_ids, (1..=APPENDERS * 2).collect::<Vec<_>>());
    assert_eq!(
        per_exchange,
        (1..=APPENDERS)
            .map(|id| (id, 2))
            .collect::<BTreeMap<_, _>>()
    );
    assert_eq!(counters(&snapshot.recent_meta), (APPENDERS * 2, APPENDERS));
    fixture.close().await;
}

#[tokio::test]
async fn removing_a_marker_allows_only_that_exchange_again() {
    let fixture = Fixture::open().await;
    for key in ["keep", "remove"] {
        assert_eq!(fixture.append(exchange(key, "q", "a")).await, Ok(true));
    }
    for _ in 0..2 {
        assert_eq!(
            fixture
                .repo
                .remove_applied_exchange(SID, " remove ", None)
                .await,
            Ok(())
        );
    }
    let keep = fixture.append(exchange("keep", "q", "a")).await;
    let remove = fixture.append(exchange("remove", "q", "a")).await;
    assert_eq!((keep, remove), (Ok(false), Ok(true)));
    assert_eq!(fixture.snapshot().await.recent_meta.exchange_seq, 3);
    fixture.close().await;
}

#[tokio::test]
async fn removal_waits_for_a_held_writer_until_its_deadline() {
    let fixture = Fixture::open().await;
    assert_eq!(
        fixture.append(exchange("", "first", "answer")).await,
        Ok(true)
    );
    let held = hold_writer(&fixture.state.db).await;
    let deadline = Some(Instant::now() + Duration::from_millis(100));
    let removed = fixture
        .repo
        .remove_applied_exchange(SID, "a", deadline)
        .await;
    assert_eq!(removed, Err(ContextError::Expired));
    held.release().await;
    assert_eq!(
        fixture.append(exchange("", "new", "answer")).await,
        Ok(true)
    );
    fixture.close().await;
}

#[tokio::test]
async fn commit_rejects_a_prefix_mismatch_and_trims_only_on_commit() {
    let fixture = Fixture::open().await;
    for (prompt, answer) in [("u1", "a1"), ("u2", "a2")] {
        assert_eq!(fixture.append(exchange("", prompt, answer)).await, Ok(true));
    }
    fixture
        .exec(
            "INSERT INTO session_context_parts(session_id,part) VALUES (?1,'applied_exchanges')",
            vec![text(SID)],
        )
        .await;
    fixture
        .exec(
            "INSERT INTO session_context_items(session_id,part,item_key) VALUES (?1,'applied_exchanges','message:commit')",
            vec![text(SID)],
        )
        .await;
    let before = fixture.snapshot().await;
    let mut mismatch = commit_params(&before, 1, &base_state());
    mismatch.expected_first_raw_json = "mismatch".into();
    let rejected = fixture.repo.commit_compaction(mismatch, None).await;
    assert_eq!(
        (rejected, fixture.snapshot().await.recent.len()),
        (Err(ContextError::PrefixFirstMismatch), 4)
    );
    let params = commit_params(&before, 1, &base_state());
    assert_eq!(fixture.repo.commit_compaction(params, None).await, Ok(()));
    let after = fixture.snapshot().await;
    assert_eq!(fixture.contents().await, ["u2", "a2"]);
    assert_eq!(
        (
            after.recent_meta.recent_turns_exact,
            after.recent_meta.recent_exchanges_exact
        ),
        (2, 1)
    );
    let ttl = fixture
        .ttl_ms("applied_exchanges")
        .await
        .expect("applied expiry");
    assert!(ttl > 0 && ttl <= 120_000, "{ttl}");
    fixture.close().await;
}

#[tokio::test]
async fn full_prefix_commit_keeps_state_and_empties_recent() {
    let fixture = Fixture::open().await;
    assert_eq!(fixture.append(exchange("", "u1", "a1")).await, Ok(true));
    let before = fixture.snapshot().await;
    let last = before.recent.last().expect("last turn").turn_id;
    let goal = GoalField {
        text: "preserve after trim".into(),
        priority: "high".into(),
        updated_turn_id: last,
        evidence_turn_ids: Vec::new(),
    };
    let state = CanonicalState {
        session_goal: Some(goal.clone()),
        ..base_state()
    };
    let params = commit_params(&before, before.recent.len() - 1, &state);
    assert_eq!(fixture.repo.commit_compaction(params, None).await, Ok(()));
    let after = fixture.snapshot().await;
    assert_eq!(after.state.session_goal, Some(goal));
    assert_eq!(
        (
            after.state_meta.summary_version,
            after.state_meta.last_compacted_turn_id
        ),
        (1, last)
    );
    let window = (
        after.recent.len(),
        after.recent_meta.recent_turns_exact,
        after.recent_meta.recent_exchanges_exact,
    );
    assert_eq!(window, (0, 0, 0));
    fixture.close().await;
}

async fn assert_lifecycle_expiry(fixture: &Fixture) {
    for part in PARTS {
        let ttl = fixture.ttl_ms(part).await.expect("part expiry");
        assert!((60_000..=120_000).contains(&ttl), "{part} {ttl}");
    }
}

async fn prune_two(db: &Arc<StateDb>) -> usize {
    db.write(WriteOptions::default(), |tx| prune_expired(tx, 2))
        .await
        .map_err(ContextError::from_write)
        .expect("prune expired parts")
}

async fn compact_first_exchange(fixture: &Fixture, repo: &Repository) {
    let first = repo
        .append_exchange(exchange("first", "one", "two"), None)
        .await;
    let before = fixture.snapshot().await;
    assert_eq!((first, before.recent_meta.overflow_flag), (Ok(true), true));
    let params = commit_params(&before, 1, &base_state());
    assert_eq!(repo.commit_compaction(params, None).await, Ok(()));
}

#[tokio::test]
async fn retention_follows_compaction_pin_and_expiry() {
    let fixture = Fixture::open().await;
    let repo = Repository::new(Arc::clone(&fixture.state.db), 1);
    let append = |key: &str| repo.append_exchange(exchange(key, "one", "two"), None);
    compact_first_exchange(&fixture, &repo).await;
    fixture.set_expiry(Some(5_000)).await;
    assert_eq!(append("second").await, Ok(true));
    assert_lifecycle_expiry(&fixture).await;
    fixture.set_pinned(true).await;
    fixture.set_expiry(None).await;
    assert_eq!(append("third").await, Ok(true));
    assert_eq!(fixture.ttl_ms("applied_exchanges").await, None);
    fixture.set_pinned(false).await;
    fixture.set_expiry(Some(-1_000)).await;
    let expired = fixture.snapshot().await;
    assert_eq!(
        (expired.recent.len(), expired.state_meta.summary_version),
        (0, 0)
    );
    assert_eq!(prune_two(&fixture.state.db).await, 2);
    assert_eq!(append("third").await, Ok(true));
    let fresh = fixture.snapshot().await;
    assert_eq!((fresh.recent.len(), fresh.recent_meta.exchange_seq), (2, 1));
    fixture.close().await;
}

#[tokio::test]
async fn prune_expired_honours_the_expiry_boundary_and_the_batch_limit() {
    let fixture = Fixture::open().await;
    assert_eq!(fixture.append(exchange("k", "q", "a")).await, Ok(true));
    fixture
        .exec(
            "UPDATE session_context_parts SET expires_at=?2 WHERE session_id=?1 AND part IN ('recent','recent_meta')",
            vec![text(SID), ms_from_now(60_000)],
        )
        .await;
    fixture
        .exec(
            "UPDATE session_context_parts SET expires_at=?2 WHERE session_id=?1 AND part='applied_exchanges'",
            vec![text(SID), ms_from_now(-1)],
        )
        .await;
    let pruned = fixture
        .state
        .db
        .write(WriteOptions::default(), |tx| {
            Ok::<_, ContextError>((prune_expired(tx, 0)?, prune_expired(tx, 5)?))
        })
        .await
        .map_err(ContextError::from_write);
    assert_eq!(pruned, Ok((0, 1)));
    let left = fixture
        .count("SELECT count(*) FROM session_context_parts")
        .await;
    assert_eq!(left, 2);
    fixture.close().await;
}

#[tokio::test]
async fn compaction_accepts_turn_rows_written_with_html_escapes() {
    let fixture = Fixture::open().await;
    let appended = fixture
        .append(exchange("message:1", "<b>질문</b> & 1", "답변 <ok>"))
        .await;
    assert_eq!(appended, Ok(true));
    fixture
        .exec(
            "UPDATE session_context_items SET body=replace(replace(replace(body,'<','\\u003c'),'>','\\u003e'),'&','\\u0026') WHERE session_id=?1 AND part='recent'",
            vec![text(SID)],
        )
        .await;
    let snapshot = fixture.snapshot().await;
    assert_eq!(snapshot.recent[0].content, "<b>질문</b> & 1");
    let patch = Patch {
        segment_summary: "segment".into(),
        ..Patch::default()
    };
    let params = CommitParams::compacted(&CompactedBatch {
        sid: SID,
        state_meta: &snapshot.state_meta,
        prefix: &snapshot.recent,
        replay: snapshot
            .recent
            .iter()
            .map(|turn| turn.replay_tokens_est)
            .sum(),
        patch: &patch,
        next_state: &base_state(),
        ttl_seconds: 120,
    })
    .expect("commit params");
    assert_eq!(fixture.repo.commit_compaction(params, None).await, Ok(()));
    assert_eq!(fixture.snapshot().await.recent.len(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn append_persists_assistant_persona_while_legacy_turns_stay_readable() {
    let fixture = Fixture::open().await;
    let legacy = exchange("message:1", "legacy q", "legacy a");
    assert_eq!(fixture.append(legacy).await, Ok(true));
    let mut switched = exchange("message:2", "miku q", "miku a");
    switched.persona = Some("miku".into());
    assert_eq!(fixture.append(switched).await, Ok(true));
    let snapshot = fixture.snapshot().await;
    assert_eq!(snapshot.recent.len(), 4);
    assert_eq!(snapshot.recent[0].persona, None);
    assert_eq!(snapshot.recent[1].persona, None);
    assert_eq!(snapshot.recent[2].persona, None);
    assert_eq!(snapshot.recent[3].persona.as_deref(), Some("miku"));
    fixture.close().await;
}

#[tokio::test]
async fn a_counted_exchange_cannot_reappear_after_reset_and_restart() {
    use crate::session::{MetadataRepo, TurnApplication, reset_session_memory};
    let fixture = Fixture::open().await;
    let original = exchange("message:before-reset", "old question", "old answer");
    assert_eq!(fixture.append(original.clone()).await, Ok(true));
    MetadataRepo::new(Arc::clone(&fixture.state.db))
        .increment_turn_count_once(
            TurnApplication {
                session_id: SID,
                canonical_message_id: &original.idempotency_key,
                preview: "old question",
            },
            WriteOptions::default(),
        )
        .await
        .expect("count");
    fixture
        .state
        .db
        .write(WriteOptions::default(), |tx| reset_session_memory(tx, SID))
        .await
        .expect("reset");
    fixture.state.db.close().await.expect("close");
    let reopened = Arc::new(fixture.state.reopen().await);
    let repo = Repository::new(Arc::clone(&reopened), 0);
    assert_eq!(repo.append_exchange(original, None).await, Ok(false));
    assert_eq!(repo.load(SID).await.expect("load").recent.len(), 0);
    assert_eq!(
        repo.append_exchange(
            exchange("message:after-reset", "new question", "new answer"),
            None
        )
        .await,
        Ok(true)
    );
    assert_eq!(repo.load(SID).await.expect("load").recent.len(), 2);
    reopened.close().await.expect("close reopened");
}
