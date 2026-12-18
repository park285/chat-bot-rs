use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use super::super::SessionOwner;
use super::super::memoryv2::memtypes::Timestamp;
use super::super::metadata::truncate_preview;
use super::super::{
    SessionError, TurnApplication, TurnCountApplyResult, prune_turn_applications_before,
};
use super::{Fixture, OWNER, ROOM, USER, metadata, sid};
use chatbot_state::testsupport::text;

const SEED_METADATA: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,thread_id,seq,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,0,0)";

fn seed_args(session_id: &str, owner: SessionOwner<'_>, thread_id: &str, seq: i64) -> Vec<Value> {
    let mut args = [session_id, owner.room_id, owner.user_id, thread_id]
        .map(text)
        .to_vec();
    args.push(Value::Integer(seq));
    args
}

#[tokio::test]
async fn upsert_cannot_overwrite_a_foreign_owner_or_a_tombstone() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture
        .exec(
            SEED_METADATA,
            seed_args(&id, SessionOwner::new("original-room", USER), "origin", 1),
        )
        .await;
    let mut foreign = metadata(&id, "origin", 1);
    foreign.room_id = "foreign-room".into();
    foreign.preview = "foreign".into();
    assert_eq!(
        fixture.upsert(&foreign).await,
        Err(SessionError::PublicationBlocked)
    );
    let kept = fixture
        .repo
        .resolve_thread(SessionOwner::new("original-room", USER), "origin")
        .await
        .expect("resolve");
    assert_eq!(
        (
            kept.metadata.session_id.as_str(),
            kept.metadata.preview.as_str()
        ),
        (id.as_str(), "")
    );
    fixture
        .exec(
            "INSERT INTO session_deletion_tombstones(session_id, deleted_at) VALUES (?1, 0)",
            vec![text(&id)],
        )
        .await;
    foreign.room_id = "original-room".into();
    assert_eq!(
        fixture.upsert(&foreign).await,
        Err(SessionError::PublicationBlocked)
    );
    fixture.close().await;
}

#[tokio::test]
async fn resolve_thread_uses_the_exact_conversation_scope() {
    let fixture = Fixture::open().await;
    let updated = Timestamp::from_unix_millis(1_700_000_000_123).expect("timestamp");
    let mut exact = metadata("sid-thread", "thread-a", 1);
    exact.updated_at = updated;
    fixture
        .upsert_all(&[
            exact,
            metadata("sid-other-thread", "thread-b", 2),
            metadata("sid-root", "", 3),
        ])
        .await;
    let resolved = fixture
        .repo
        .resolve_thread(OWNER, " thread-a ")
        .await
        .expect("resolve");
    assert_eq!(
        (
            resolved.metadata.session_id.as_str(),
            resolved.metadata.updated_at
        ),
        ("sid-thread", updated)
    );
    for (room, user, thread) in [
        (ROOM, USER, "missing-thread"),
        ("other", USER, "thread-a"),
        (ROOM, "other", "thread-a"),
        (ROOM, USER, " "),
    ] {
        let missing = fixture
            .repo
            .resolve_thread(SessionOwner::new(room, user), thread)
            .await;
        assert_eq!(
            missing,
            Err(SessionError::MetadataNotFound),
            "{room} {user} {thread}"
        );
    }
    fixture.close().await;
}

#[tokio::test]
async fn session_ids_lookup_is_empty_for_no_ids_and_orders_by_recency() {
    let fixture = Fixture::open().await;
    assert_eq!(fixture.repo.get_by_session_ids(&[]).await, Ok(Vec::new()));
    let mut metas = Vec::new();
    for (index, millis) in [(1_i64, 1_000_i64), (2, 3_000), (3, 2_000)] {
        let mut meta = metadata(&format!("sid-{index}"), "", index);
        meta.updated_at = Timestamp::from_unix_millis(millis).expect("timestamp");
        metas.push(meta);
    }
    fixture.upsert_all(&metas).await;
    let ids = ["sid-1", "sid-2", "sid-3", "missing"].map(str::to_owned);
    let found = fixture.repo.get_by_session_ids(&ids).await.expect("lookup");
    let order: Vec<&str> = found.iter().map(|meta| meta.session_id.as_str()).collect();
    assert_eq!(order, ["sid-2", "sid-3", "sid-1"]);
    fixture.close().await;
}

#[tokio::test]
async fn next_seq_allocates_unique_values_under_concurrency() {
    let fixture = Fixture::open().await;
    let tasks: Vec<_> = (0..64)
        .map(|_| {
            let repo = super::super::MetadataRepo::new(fixture.db());
            tokio::spawn(async move {
                repo.next_seq(SessionOwner::new("room-seq", "user-seq"), None)
                    .await
            })
        })
        .collect();
    let mut seqs = Vec::new();
    for task in tasks {
        seqs.push(task.await.expect("next seq task").expect("next seq"));
    }
    seqs.sort_unstable();
    assert_eq!(seqs, (1..=64).collect::<Vec<_>>());
    assert_eq!(
        fixture
            .repo
            .next_seq(SessionOwner::new(" ", USER), None)
            .await,
        Err(SessionError::IdentityRequired)
    );
    fixture.close().await;
}

#[tokio::test]
async fn next_seq_starts_after_existing_rows_and_recovers_a_missing_counter() {
    let fixture = Fixture::open().await;
    let owner = |name: &'static str| SessionOwner::new(name, name);
    let seed =
        |id: String, name, seq| fixture.exec(SEED_METADATA, seed_args(&id, owner(name), "", seq));
    let next = |name| fixture.repo.next_seq(owner(name), None);
    seed("backfill".into(), "b", 1).await;
    assert_eq!(next("b").await, Ok(2));
    for seq in 1..=5 {
        seed(format!("heal-{seq}"), "h", seq).await;
    }
    fixture
        .exec("INSERT INTO session_sequence_counters (room_id, user_id, next_seq) VALUES ('o', 'o', 99)", Vec::new())
        .await;
    let first = next("h").await;
    fixture
        .exec(
            "DELETE FROM session_sequence_counters WHERE room_id = 'h'",
            Vec::new(),
        )
        .await;
    assert_eq!(
        (first, next("h").await, next("o").await),
        (Ok(6), Ok(6), Ok(99))
    );
    fixture.close().await;
}

#[test]
fn previews_are_trimmed_and_cut_at_forty_characters() {
    let long = "가".repeat(41);
    let cases = [
        ("", ""),
        ("hello", "hello"),
        ("  hello  ", "hello"),
        (long.as_str(), &long[..120]),
    ];
    for (input, want) in cases {
        assert_eq!(truncate_preview(input), want);
    }
    assert_eq!(
        truncate_preview(&format!("  {}🙂🙂  ", "a".repeat(39)))
            .chars()
            .count(),
        40
    );
}

async fn increment(
    fixture: &Fixture,
    session_id: &str,
    key: &str,
) -> Result<TurnCountApplyResult, SessionError> {
    fixture
        .repo
        .increment_turn_count_once(
            TurnApplication {
                session_id,
                canonical_message_id: key,
                preview: " 질문 미리보기 ",
            },
            WriteOptions::default(),
        )
        .await
}

const APPLIED: TurnCountApplyResult = TurnCountApplyResult {
    session_found: true,
    applied: true,
};
const SKIPPED: TurnCountApplyResult = TurnCountApplyResult {
    session_found: true,
    applied: false,
};

#[tokio::test]
async fn turn_count_applies_each_canonical_message_once() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    assert_eq!(increment(&fixture, &id, "message:1").await, Ok(APPLIED));
    assert_eq!(
        increment(&fixture, &format!(" {id} "), " message:1 ").await,
        Ok(SKIPPED)
    );
    assert_eq!(increment(&fixture, &id, "message:2").await, Ok(APPLIED));
    let meta = fixture.repo.get_by_seq(OWNER, 1).await.expect("metadata");
    assert_eq!(
        (meta.turn_count, meta.preview.as_str()),
        (2, "질문 미리보기")
    );
    assert_eq!(fixture.repo.reset_turn_count(&id, None).await, Ok(()));
    let reset = fixture
        .repo
        .get_by_seq(OWNER, 1)
        .await
        .map(|m| m.turn_count);
    let blank = [
        increment(&fixture, " ", "m").await,
        increment(&fixture, "s", " ").await,
    ];
    assert_eq!(
        (reset, blank),
        (Ok(0), [Err(SessionError::IdentityRequired); 2])
    );
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_turn_count_retries_apply_exactly_once() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let (repo, id) = (super::super::MetadataRepo::new(fixture.db()), id.clone());
            tokio::spawn(async move {
                repo.increment_turn_count_once(
                    TurnApplication {
                        session_id: &id,
                        canonical_message_id: "message:race",
                        preview: "p",
                    },
                    WriteOptions::default(),
                )
                .await
            })
        })
        .collect();
    let mut applied = 0;
    for task in tasks {
        applied += usize::from(
            task.await
                .expect("increment task")
                .expect("increment")
                .applied,
        );
    }
    let meta = fixture.repo.get_by_seq(OWNER, 1).await.expect("metadata");
    assert_eq!((applied, meta.turn_count), (1, 1));
    fixture.close().await;
}

#[tokio::test]
async fn turn_count_does_not_apply_after_metadata_deletion() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    fixture.delete_metadata(&id).await;
    assert_eq!(
        increment(&fixture, &id, "message:gone").await,
        Ok(TurnCountApplyResult::default())
    );
    let receipts = fixture
        .count("SELECT count(*) FROM session_turn_applications", Vec::new())
        .await;
    assert_eq!(
        (receipts, fixture.repo.get_by_seq(OWNER, 1).await),
        (0, Err(SessionError::MetadataNotFound))
    );
    fixture.close().await;
}

#[tokio::test]
async fn turn_application_pruning_keeps_recent_and_honours_the_limit() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    for (key, at) in [("old-1", 1_i64), ("old-2", 2), ("new", i64::MAX / 2)] {
        fixture
            .exec(
                "INSERT INTO session_turn_applications(session_id, canonical_message_id, applied_at) VALUES (?1, ?2, ?3)",
                vec![text(&id), text(key), Value::Integer(at)],
            )
            .await;
    }
    let before = std::time::SystemTime::now();
    assert_eq!(
        prune_turn_applications_before(&fixture.state.db, before, 1, None).await,
        Ok(1)
    );
    assert_eq!(
        prune_turn_applications_before(&fixture.state.db, before, 10, None).await,
        Ok(1)
    );
    let left = fixture
        .count("SELECT count(*) FROM session_turn_applications", Vec::new())
        .await;
    assert_eq!(left, 1);
    fixture.close().await;
}
