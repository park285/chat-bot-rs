use sqlitedb::WriteOptions;

use super::super::SessionOwner;
use super::super::{
    MetadataRepo, SessionError, THREAD_BINDINGS_PER_OWNER, ThreadResolutionSource,
    bind_reply_thread,
};
use super::{Fixture, OWNER, ROOM, USER, binding, metadata};
use chatbot_state::testsupport::text;

async fn resolved(
    fixture: &Fixture,
    thread: &str,
) -> Result<(String, ThreadResolutionSource), SessionError> {
    let resolution = fixture.repo.resolve_thread(OWNER, thread).await?;
    Ok((resolution.metadata.session_id, resolution.source))
}

#[tokio::test]
async fn resolution_prefers_exact_metadata_then_explicit_then_implicit() {
    let fixture = Fixture::open().await;
    fixture
        .upsert_all(&[
            metadata("exact", "thread-exact", 1),
            metadata("root", "", 2),
        ])
        .await;
    assert_eq!(
        fixture
            .repo
            .bind_thread(&binding("thread-alias", "root"), None)
            .await,
        Ok(true)
    );
    assert_eq!(
        resolved(&fixture, "thread-alias").await,
        Ok(("root".into(), ThreadResolutionSource::DurableBinding))
    );
    fixture.seed_binding("thread-exact", "root").await;
    assert_eq!(
        resolved(&fixture, "thread-exact").await,
        Ok(("exact".into(), ThreadResolutionSource::ExactMetadata))
    );
    fixture.seed_binding("thread-implicit", "root").await;
    assert_eq!(
        resolved(&fixture, "thread-implicit").await,
        Ok(("root".into(), ThreadResolutionSource::ImplicitReply))
    );
    assert_eq!(
        fixture
            .repo
            .bind_thread(&binding("thread-implicit", "root"), None)
            .await,
        Ok(true)
    );
    assert_eq!(
        resolved(&fixture, "thread-implicit").await,
        Ok(("root".into(), ThreadResolutionSource::DurableBinding))
    );
    let other_user = fixture
        .repo
        .resolve_thread(SessionOwner::new(ROOM, "user-other"), "thread-implicit")
        .await;
    assert_eq!(other_user, Err(SessionError::MetadataNotFound));
    fixture.close().await;
}

#[tokio::test]
async fn bindings_are_immutable_and_conflicts_are_permanent() {
    let fixture = Fixture::open().await;
    fixture
        .upsert_all(&[metadata("first", "", 1), metadata("second", "", 2)])
        .await;
    let shared = binding("thread-shared", "first");
    assert_eq!(fixture.repo.bind_thread(&shared, None).await, Ok(true));
    assert_eq!(fixture.repo.bind_thread(&shared, None).await, Ok(false));
    let conflict = fixture
        .repo
        .bind_thread(&binding("thread-shared", "second"), None)
        .await;
    assert_eq!(conflict, Err(SessionError::ThreadBindingConflict));
    assert_eq!(
        resolved(&fixture, "thread-shared").await.map(|(id, _)| id),
        Ok("first".into())
    );
    let incomplete = fixture.repo.bind_thread(&binding(" ", "first"), None).await;
    assert_eq!(incomplete, Err(SessionError::ThreadBindingIncomplete));
    fixture.close().await;
}

#[tokio::test]
async fn bindings_are_isolated_per_owner_and_cascade_on_delete() {
    let fixture = Fixture::open().await;
    let mut other = metadata("other-root", "", 1);
    other.user_id = "user-b".into();
    fixture.upsert_all(&[metadata("root", "", 1), other]).await;
    let mut other_binding = binding("same-thread", "other-root");
    other_binding.user_id = "user-b".into();
    assert_eq!(
        fixture
            .repo
            .bind_thread(&binding("same-thread", "root"), None)
            .await,
        Ok(true)
    );
    assert_eq!(
        fixture.repo.bind_thread(&other_binding, None).await,
        Ok(true)
    );
    fixture.delete_metadata("root").await;
    assert_eq!(
        resolved(&fixture, "same-thread").await,
        Err(SessionError::MetadataNotFound)
    );
    let kept = fixture
        .repo
        .resolve_thread(SessionOwner::new(ROOM, "user-b"), "same-thread")
        .await
        .map(|r| r.metadata.session_id);
    assert_eq!(kept, Ok("other-root".into()));
    fixture.close().await;
}

#[tokio::test]
async fn binding_capacity_evicts_the_oldest_binding() {
    let fixture = Fixture::open().await;
    fixture.upsert_all(&[metadata("root", "", 1)]).await;
    for index in 0..THREAD_BINDINGS_PER_OWNER {
        fixture
            .exec(
                "INSERT INTO session_thread_bindings (room_id, user_id, thread_id, session_id, created_at, binding_kind) VALUES (?1, ?2, ?3, 'root', ?4, 'explicit_load')",
                vec![text(ROOM), text(USER), text(&format!("thread-{index:03}")), sqlitedb::rusqlite::types::Value::Integer(index)],
            )
            .await;
    }
    assert_eq!(
        fixture
            .repo
            .bind_thread(&binding("thread-over-cap", "root"), None)
            .await,
        Ok(true)
    );
    let count = fixture
        .count("SELECT count(*) FROM session_thread_bindings", Vec::new())
        .await;
    assert_eq!(count, THREAD_BINDINGS_PER_OWNER);
    assert_eq!(
        resolved(&fixture, "thread-000").await,
        Err(SessionError::MetadataNotFound)
    );
    assert_eq!(
        resolved(&fixture, "thread-over-cap")
            .await
            .map(|(id, _)| id),
        Ok("root".into())
    );
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_duplicate_binding_creates_one_row() {
    let fixture = Fixture::open().await;
    fixture.upsert_all(&[metadata("root", "", 1)]).await;
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let repo = MetadataRepo::new(fixture.db());
            tokio::spawn(async move {
                repo.bind_thread(&binding("thread-concurrent", "root"), None)
                    .await
            })
        })
        .collect();
    let mut created = 0;
    for task in tasks {
        created += usize::from(task.await.expect("bind task").expect("bind thread"));
    }
    assert_eq!(created, 1);
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_exact_thread_inserts_allow_one_owner() {
    let fixture = Fixture::open().await;
    let tasks: Vec<_> = (1..=2)
        .map(|seq| {
            let repo = MetadataRepo::new(fixture.db());
            let meta = metadata(&format!("exact-{seq}"), "same-exact-thread", seq);
            tokio::spawn(async move { repo.upsert(&meta, None).await })
        })
        .collect();
    let mut outcomes = Vec::new();
    for task in tasks {
        let outcome = task.await.expect("upsert task");
        outcomes.push((
            outcome.is_ok(),
            outcome
                .err()
                .is_some_and(SessionError::is_thread_binding_permanent),
        ));
    }
    outcomes.sort_unstable();
    assert_eq!(outcomes, [(false, true), (true, false)]);
    fixture.close().await;
}

#[tokio::test]
async fn deleting_owner_and_reply_binding_rules_hold() {
    let fixture = Fixture::open().await;
    fixture
        .upsert_all(&[
            metadata("session", "origin-thread", 1),
            metadata("reply", "", 2),
        ])
        .await;
    let reply = binding("reply-thread", "reply");
    let bound = fixture
        .db()
        .write(WriteOptions::default(), move |tx| {
            bind_reply_thread(tx, &reply)
        })
        .await;
    assert!(bound.is_ok(), "{bound:?}");
    assert_eq!(
        resolved(&fixture, "reply-thread").await.map(|(_, s)| s),
        Ok(ThreadResolutionSource::ImplicitReply)
    );
    fixture
        .exec("INSERT INTO session_deletion_tombstones (session_id, state, deleted_at) VALUES ('session', 'deleting', 0)", Vec::new())
        .await;
    let blocked = fixture
        .repo
        .bind_thread(&binding("thread-deleting", "session"), None)
        .await;
    assert_eq!(blocked, Err(SessionError::ThreadBindingOwnerUnavailable));
    let updated = fixture
        .state
        .exec(
            "UPDATE session_metadata SET thread_id = 'alias' WHERE session_id = 'session'",
            Vec::new(),
        )
        .await;
    assert!(updated.is_err());
    assert_eq!(
        resolved(&fixture, "alias").await,
        Err(SessionError::MetadataNotFound)
    );
    fixture.close().await;
}

#[test]
fn binding_errors_keep_their_sql_state() {
    let cases = [
        (SessionError::ThreadBindingConflict, Some("PTB01")),
        (SessionError::ThreadBindingOwnerUnavailable, Some("PTB02")),
        (SessionError::PublicationBlocked, None),
    ];
    for (error, state) in cases {
        assert_eq!(
            (
                error.thread_binding_sql_state(),
                error.is_thread_binding_permanent()
            ),
            (state, state.is_some())
        );
    }
}
