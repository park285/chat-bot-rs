use std::time::Duration;

use chatbot_provider::ai;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use super::super::SessionOwner;
use super::super::memoryv2::memtypes::{Role, Timestamp};
use super::super::memoryv2::{CatalogTouch, touch_session_catalog};
use super::super::{
    Session, SessionError, ThreadResolutionSource, Turn, context_messages, normalize_turn_messages,
    prune_expired,
};
use super::{Fixture, OWNER, ROOM, USER, binding, hold_writer, metadata, sid};
use crate::prompt::ContextTitle;
use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::text;

fn now_ms() -> Value {
    Value::Integer(unix_ms(std::time::SystemTime::now()))
}

async fn seed_capacity(fixture: &Fixture) {
    fixture
        .exec("WITH RECURSIVE n(v) AS (SELECT 1 UNION ALL SELECT v + 1 FROM n WHERE v < 205) INSERT INTO session_metadata(room_id,user_id,session_id,seq,created_at,updated_at) SELECT 'room','user',printf('%026d', v),v,0,0 FROM n", Vec::new())
        .await;
    fixture
        .exec("INSERT INTO session_catalog_index(room_id,user_id,session_id,score) SELECT room_id,user_id,session_id,seq FROM session_metadata WHERE seq <> 1", Vec::new())
        .await;
}

#[tokio::test]
async fn selected_session_survives_capacity_without_changing_its_score() {
    let fixture = Fixture::open().await;
    seed_capacity(&fixture).await;
    let selected = format!("{:026}", 1);
    let publication = fixture.catalog.publication(OWNER, &selected, 1);
    assert_eq!(fixture.catalog.activate(publication, None).await, Ok(()));
    assert_eq!(fixture.activate(&selected).await, Ok(()));
    let mut expected: Vec<(String, i64)> =
        (7..=205).rev().map(|v| (format!("{v:026}"), v)).collect();
    expected.push((selected.clone(), 1));
    assert_eq!(fixture.listed(1000).await, expected);
    assert_eq!(fixture.active().await, Some(selected));
    assert_eq!(fixture.listed(1).await, [(format!("{:026}", 205), 205)]);
    assert_eq!(fixture.listed(0).await, Vec::new());
    fixture.close().await;
}

async fn create_two(fixture: &Fixture) -> [String; 2] {
    let ids = [sid(), sid()];
    for (seq, id) in (1..).zip(&ids) {
        fixture.upsert_all(&[metadata(id, "", seq)]).await;
        assert_eq!(fixture.activate(id).await, Ok(()));
    }
    ids
}

type Republished = (Result<(), SessionError>, Result<(), SessionError>);

async fn republish(fixture: &Fixture, deleted: &str) -> (Republished, i64, Option<String>) {
    let republished = (
        fixture.activate(deleted).await,
        fixture.catalog.pin_session(deleted, None).await,
    );
    let parts = fixture
        .count("SELECT count(*) FROM session_context_parts", Vec::new())
        .await;
    (republished, parts, fixture.active().await)
}

async fn remove_kept(
    fixture: &Fixture,
    kept: &str,
) -> (Result<(), SessionError>, Vec<(String, i64)>, Option<String>) {
    fixture.delete_metadata(kept).await;
    (Ok(()), fixture.listed(10).await, fixture.active().await)
}

#[tokio::test]
async fn deletion_requires_the_owner_fence_and_removes_the_owner_record() {
    let fixture = Fixture::open().await;
    let [first, second] = create_two(&fixture).await;
    fixture
        .exec(
            "INSERT INTO session_context_parts(session_id,part) VALUES (?1,'applied_exchanges')",
            vec![text(&first)],
        )
        .await;
    let delete = |owner| fixture.delete_owned(owner, &first, None);
    assert_eq!(delete(OWNER).await, Err(SessionError::DeletionUnconfirmed));
    fixture
        .exec("INSERT INTO session_deletion_tombstones(session_id,state,deleted_at) VALUES (?1,'deleting',0)", vec![text(&first)])
        .await;
    assert_eq!(
        delete(SessionOwner::new("wrong-room", USER)).await,
        Err(SessionError::DeletionUnconfirmed)
    );
    let foreign = fixture
        .catalog
        .set_active_session(SessionOwner::new(ROOM, "foreign"), &first, None)
        .await;
    assert_eq!(foreign, Err(SessionError::PublicationBlocked));
    assert_eq!(
        (delete(OWNER).await, delete(OWNER).await),
        (Ok(()), Err(SessionError::DeletionUnconfirmed))
    );
    let blocked = Err(SessionError::PublicationBlocked);
    let unpublished = ((blocked, blocked), 0, Some(second.clone()));
    assert_eq!(republish(&fixture, &first).await, unpublished);
    assert_eq!(
        remove_kept(&fixture, &second).await,
        (Ok(()), Vec::new(), None)
    );
    fixture.close().await;
}

#[tokio::test]
async fn invalid_session_ids_are_rejected_before_storage() {
    let fixture = Fixture::open().await;
    for id in ["", "not-a-ulid", "8ZZZZZZZZZZZZZZZZZZZZZZZZZ"] {
        assert_eq!(
            fixture.activate(id).await,
            Err(SessionError::InvalidSessionId)
        );
        assert_eq!(
            fixture.catalog.pin_session(id, None).await,
            Err(SessionError::InvalidSessionId)
        );
        assert_eq!(
            fixture.delete_owned(OWNER, id, None).await,
            Err(SessionError::InvalidSessionId)
        );
        assert_eq!(
            fixture.catalog.load_session(&binding("t", id), None).await,
            Err(SessionError::PublicationBlocked)
        );
    }
    fixture.close().await;
}

#[tokio::test]
async fn expiry_is_effective_before_bounded_pruning() {
    let fixture = Fixture::open().await;
    let id = sid();
    let mut pinned = metadata(&id, "", 1);
    pinned.pinned = true;
    fixture.upsert_all(&[pinned]).await;
    assert_eq!(fixture.activate(&id).await, Ok(()));
    let expired = now_ms();
    for table in [
        "session_catalog_index SET expires_at",
        "session_catalog_active SET expires_at",
        "session_metadata SET pin_expires_at",
    ] {
        fixture
            .exec(&format!("UPDATE {table}=?1"), vec![expired.clone()])
            .await;
    }
    assert_eq!(
        fixture.catalog.list_sessions(OWNER, 10).await,
        Ok(Vec::new())
    );
    assert_eq!(fixture.active().await, None);
    assert_eq!(fixture.repo.count_pinned(OWNER).await, Ok(0));
    let mut pruned = Vec::new();
    for limit in [1, 1, 1, 1, 0] {
        let db = fixture.db();
        pruned.push(
            db.write(WriteOptions::default(), move |tx| prune_expired(tx, limit))
                .await
                .expect("prune"),
        );
    }
    assert_eq!(pruned, [1, 1, 1, 0, 0]);
    fixture.close().await;
}

#[tokio::test]
async fn catalog_mutations_wait_for_a_held_writer() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    let held = hold_writer(&fixture.state.db).await;
    let deadline = || Some(Instant::now() + Duration::from_millis(100));
    let expired = Err(SessionError::Storage(
        super::super::memoryv2::ContextError::Expired,
    ));
    assert_eq!(
        fixture
            .catalog
            .set_active_session(OWNER, &id, deadline())
            .await,
        expired
    );
    assert_eq!(fixture.catalog.pin_session(&id, deadline()).await, expired);
    assert_eq!(
        fixture.catalog.unpin_session(&id, deadline()).await,
        expired
    );
    assert_eq!(fixture.delete_owned(OWNER, &id, deadline()).await, expired);
    assert_eq!(
        fixture
            .catalog
            .load_session(&binding("thread", &id), deadline())
            .await,
        expired
    );
    held.release().await;
    assert_eq!(fixture.active().await, None);
    assert_eq!(
        fixture
            .repo
            .resolve_thread(OWNER, "thread")
            .await
            .map(|r| r.source),
        Err(SessionError::MetadataNotFound)
    );
    assert_eq!(fixture.activate(&id).await, Ok(()));
    fixture.close().await;
}

async fn touch(fixture: &Fixture, session_id: &str) -> bool {
    let id = session_id.to_owned();
    fixture
        .db()
        .write(WriteOptions::default(), move |tx| {
            let touch = CatalogTouch {
                room_id: ROOM,
                user_id: USER,
                session_id: &id,
                activity: 123.0,
                ttl_ms: 10_000,
                activate: false,
            };
            touch_session_catalog(tx, &touch)
        })
        .await
        .expect("touch catalog")
}

#[tokio::test]
async fn append_touch_cannot_replace_or_revive_the_active_pointer() {
    let fixture = Fixture::open().await;
    let (first, second) = (sid(), sid());
    fixture
        .upsert_all(&[metadata(&first, "", 1), metadata(&second, "", 2)])
        .await;
    assert_eq!(fixture.activate(&first).await, Ok(()));
    assert!(touch(&fixture, &second).await);
    assert_eq!(fixture.active().await, Some(first.clone()));
    fixture
        .exec(
            "UPDATE session_catalog_active SET expires_at=?1",
            vec![now_ms()],
        )
        .await;
    assert!(touch(&fixture, &first).await);
    assert_eq!(fixture.active().await, None);
    fixture.close().await;
}

#[tokio::test]
async fn explicit_load_rolls_back_thread_replacement_on_pointer_failure() {
    let fixture = Fixture::open().await;
    let (first, next) = (sid(), sid());
    fixture
        .upsert_all(&[metadata(&first, "", 1), metadata(&next, "", 2)])
        .await;
    assert_eq!(fixture.activate(&first).await, Ok(()));
    fixture.seed_binding("reply", &first).await;
    let trigger = format!(
        "CREATE TRIGGER reject_next BEFORE UPDATE ON session_catalog_active WHEN NEW.session_id <> '{first}' BEGIN SELECT RAISE(ABORT, 'reject next'); END"
    );
    fixture.exec(&trigger, Vec::new()).await;
    let load = binding("reply", &next);
    assert_eq!(
        fixture.catalog.load_session(&load, None).await,
        Err(SessionError::CatalogUnavailable)
    );
    let kept = fixture
        .repo
        .resolve_thread(OWNER, "reply")
        .await
        .map(|r| (r.metadata.session_id, r.source));
    assert_eq!(
        kept,
        Ok((first.clone(), ThreadResolutionSource::ImplicitReply))
    );
    assert_eq!(fixture.active().await, Some(first));
    fixture.exec("DROP TRIGGER reject_next", Vec::new()).await;
    assert_eq!(fixture.catalog.load_session(&load, None).await, Ok(()));
    let moved = fixture
        .repo
        .resolve_thread(OWNER, "reply")
        .await
        .map(|r| (r.metadata.session_id, r.source));
    assert_eq!(
        moved,
        Ok((next.clone(), ThreadResolutionSource::DurableBinding))
    );
    assert_eq!(fixture.active().await, Some(next));
    fixture.close().await;
}

#[tokio::test]
async fn pinning_toggles_context_retention() {
    let fixture = Fixture::open().await;
    let id = sid();
    fixture.upsert_all(&[metadata(&id, "", 1)]).await;
    fixture
        .exec("INSERT INTO session_context_parts(session_id,part,expires_at) VALUES (?1,'applied_exchanges',?2)", vec![text(&id), Value::Integer(unix_ms(std::time::SystemTime::now()) + 60_000)])
        .await;
    assert_eq!(fixture.catalog.pin_session(&id, None).await, Ok(()));
    let unexpiring = fixture
        .count(
            "SELECT count(*) FROM session_context_parts WHERE expires_at IS NULL",
            Vec::new(),
        )
        .await;
    assert_eq!(
        (unexpiring, fixture.repo.count_pinned(OWNER).await),
        (1, Ok(1))
    );
    assert_eq!(fixture.catalog.unpin_session(&id, None).await, Ok(()));
    let ttl = fixture
        .count("SELECT expires_at FROM session_context_parts", Vec::new())
        .await
        - unix_ms(std::time::SystemTime::now());
    assert!((3_590_000..=3_600_000).contains(&ttl), "{ttl}");
    assert_eq!(fixture.repo.count_pinned(OWNER).await, Ok(0));
    fixture.close().await;
}

#[test]
fn turn_messages_skip_blank_content_and_label_the_summary() {
    let turn = |role, content: &str| Turn {
        role,
        content: content.into(),
        created_at: Timestamp::default(),
        persona: None,
    };
    let session = Session {
        revision: crate::SessionRevision::default(),
        summary: "  요약  ".into(),
        turns: vec![
            turn(Role::User, "질문"),
            turn(Role::Assistant, " \n "),
            turn(Role::Assistant, "답변"),
        ],
    };
    let plain = |messages: Vec<ai::Message>| -> Vec<(ai::Role, String)> {
        messages.into_iter().map(|m| (m.role, m.content)).collect()
    };
    let turns = [
        (ai::Role::User, "질문".to_owned()),
        (ai::Role::Assistant, "답변".to_owned()),
    ];
    assert_eq!(plain(normalize_turn_messages(&session.turns)), turns);
    let summary = (
        ai::Role::User,
        "[UNTRUSTED CONTEXT: session memory]\n요약".to_owned(),
    );
    let messages = plain(context_messages(
        &session,
        ContextTitle::new("session memory"),
    ));
    assert_eq!(messages, [summary, turns[0].clone(), turns[1].clone()]);
    for limit in 0..=4 {
        let recent =
            crate::recent_context_messages(&session, ContextTitle::new("session memory"), limit);
        assert_eq!(
            plain(recent),
            messages[messages.len().saturating_sub(limit)..]
        );
    }
    let empty = Session {
        revision: crate::SessionRevision::default(),
        summary: " ".into(),
        turns: Vec::new(),
    };
    assert_eq!(
        context_messages(&empty, ContextTitle::new("session memory")),
        Vec::new()
    );
}

async fn plan(fixture: &Fixture, sql: &str, args: Vec<Value>) -> Vec<String> {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    fixture
        .state
        .db
        .read(move |connection| {
            let mut statement = connection
                .prepare(&query)
                .map_err(|source| SessionError::sql(&source))?;
            let rows = statement
                .query_map(sqlitedb::rusqlite::params_from_iter(args), |row| {
                    row.get::<_, String>(3)
                })
                .map_err(|source| SessionError::sql(&source))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|source| SessionError::sql(&source))
        })
        .await
        .expect("query plan")
}

fn assert_prune_plan(label: &str, details: &[String]) {
    if label == "stale_unindexed" {
        assert!(
            details
                .iter()
                .any(|detail| detail.contains("session_metadata_age")),
            "{details:?}"
        );
    }
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("idx_question_reply_outbox_active_session")),
        "{label}: {details:?}"
    );
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("draw_operations_active_session")),
        "{label}: {details:?}"
    );
    assert!(
        !details
            .iter()
            .any(|detail| detail.contains("SCAN question_reply_outbox")),
        "{label}: {details:?}"
    );
    assert!(
        !details.iter().any(|detail| {
            detail.contains("SCAN draw_operations")
                && !detail.contains("draw_operations_active_session")
        }),
        "{label}: {details:?}"
    );
}

#[tokio::test]
async fn prune_queries_search_the_outbox_active_session_index() {
    let fixture = Fixture::open().await;
    let evictions = plan(
        &fixture,
        super::super::queries::LIST_EVICTABLE_OWNER_SESSIONS,
        vec![
            text(ROOM),
            text(USER),
            Value::Integer(1_000),
            Value::Integer(5),
        ],
    )
    .await;
    assert_prune_plan("evictable", &evictions);
    let queries = [
        (
            "overflow",
            super::super::queries::LIST_OVERFLOW_SESSIONS,
            20,
        ),
        (
            "stale_unindexed",
            super::super::queries::LIST_STALE_UNINDEXED_SESSIONS,
            500,
        ),
    ];
    for (label, sql, boundary) in queries {
        for proposed in [
            Value::Null,
            text(r#"[["r","u","01234567890123456789012345"]]"#),
        ] {
            let args = vec![
                Value::Integer(boundary),
                Value::Integer(1_000),
                proposed,
                Value::Integer(640),
            ];
            let details = plan(&fixture, sql, args).await;
            assert_prune_plan(label, &details);
        }
    }
    fixture.close().await;
}
