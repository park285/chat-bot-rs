use chatbot_features::types::LockScope;
use chatbot_state::session::{SessionId, SessionOwner, ThreadResolutionSource};
use chatbot_state::testsupport::text;
use sqlitedb::rusqlite::types::Value;

use super::{Fixture, LIMITS, ROOM, USER, context, fail_trigger};
use crate::sessioncmd::Limits;

const PINNED: &str = "SELECT pinned FROM session_metadata WHERE session_id = ?1";
const CONTEXT_PART: &str = "INSERT INTO session_context_parts(session_id, part, body, expires_at) VALUES (?1, 'state', '{}', ?2)";

#[tokio::test]
async fn load_switches_to_the_numbered_session_and_binds_the_thread() {
    let fixture = Fixture::open(LIMITS).await;
    let target = fixture.seed(3, "target-thread", "").await;
    let mut message = context("webhook-thread");
    fixture.controller.load(&mut message, "3").await;
    assert_eq!(fixture.replies(), ["loaded 3"]);
    assert_eq!(message.active_session_id, target);
    assert_eq!(
        message.session_origin_thread_id.as_deref(),
        Some("target-thread")
    );
    assert_eq!(fixture.active().await.as_deref(), Some(target.as_str()));
    let owner = SessionOwner::new(ROOM, USER);
    let metadata = &fixture.controller.stores.metadata;
    let resolution = metadata
        .resolve_thread(owner, "webhook-thread")
        .await
        .expect("bound");
    assert_eq!(resolution.metadata.session_id, target);
    assert_ne!(resolution.source, ThreadResolutionSource::ExactMetadata);
    fixture.state.close().await;
}

#[tokio::test]
async fn load_of_a_root_session_clears_the_previous_origin_thread() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.seed(1, "", "").await;
    let mut message = context("");
    message.session_origin_thread_id = Some("stale-origin".to_owned());
    fixture.controller.load(&mut message, "1").await;
    assert_eq!(fixture.replies(), ["loaded 1"]);
    assert_eq!(message.session_origin_thread_id, None);
    fixture.state.close().await;
}

#[tokio::test]
async fn numbered_commands_reject_invalid_numbers_before_locking() {
    let fixture = Fixture::open(LIMITS).await;
    let mut message = context("");
    for prompt in ["abc", "0", "-1", "", "1.5"] {
        fixture.controller.load(&mut message, prompt).await;
        fixture.controller.pin(&message, prompt).await;
        fixture.controller.unpin(&message, prompt).await;
    }
    assert!(
        fixture
            .replies()
            .iter()
            .all(|reply| reply == "invalid_number")
    );
    assert_eq!(fixture.replies().len(), 15);
    assert_eq!(fixture.locks(), []);
    fixture.state.close().await;
}

#[tokio::test]
async fn load_reports_a_missing_session() {
    let fixture = Fixture::open(LIMITS).await;
    let mut message = context("");
    fixture.controller.load(&mut message, "99").await;
    assert_eq!(fixture.replies(), ["session_not_found"]);
    assert_eq!(message.active_session_id, "");
    fixture.state.close().await;
}

#[tokio::test]
async fn load_refuses_a_session_being_deleted() {
    let fixture = Fixture::open(LIMITS).await;
    let target = fixture.seed(1, "", "").await;
    let previous = fixture.seed(2, "", "").await;
    fixture.begin_deletion(&target).await;
    let mut message = context("thread");
    message.active_session_id.clone_from(&previous);
    fixture.controller.load(&mut message, "1").await;
    assert_eq!(fixture.replies(), ["load_failed"]);
    assert_eq!(message.active_session_id, previous);
    assert_eq!(fixture.active().await.as_deref(), Some(previous.as_str()));
    fixture.state.close().await;
}

#[tokio::test]
async fn load_stays_silent_and_unchanged_when_the_session_is_busy() {
    let fixture = Fixture::open(LIMITS).await;
    let target = fixture.seed(1, "", "").await;
    let previous = fixture.seed(2, "", "").await;
    fixture.refuse(LockScope::Ask);
    let mut message = context("thread");
    fixture.controller.load(&mut message, "1").await;
    assert_eq!(fixture.replies(), Vec::<String>::new());
    assert_eq!(message.active_session_id, "");
    assert_eq!(fixture.active().await.as_deref(), Some(previous.as_str()));
    let ask = fixture
        .locks()
        .into_iter()
        .find(|(scope, _)| *scope == LockScope::Ask);
    assert_eq!(ask, Some((LockScope::Ask, target)));
    fixture.state.close().await;
}

#[tokio::test]
async fn failed_thread_binding_keeps_the_previous_session_active() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.seed(1, "", "").await;
    let previous = fixture.seed(2, "", "").await;
    let trigger = fail_trigger("binding_down", "BEFORE INSERT ON session_thread_bindings");
    fixture.exec(&trigger, Vec::new()).await;
    let mut message = context("thread");
    fixture.controller.load(&mut message, "1").await;
    assert_eq!(fixture.replies(), ["load_failed"]);
    assert_eq!(message.active_session_id, "");
    assert_eq!(fixture.active().await.as_deref(), Some(previous.as_str()));
    fixture.state.close().await;
}

#[tokio::test]
async fn pin_and_unpin_round_trip() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(2, "", "").await;
    let message = context("");
    fixture.controller.pin(&message, "2").await;
    assert!(fixture.scalar::<bool>(PINNED, &session).await);
    fixture.controller.unpin(&message, "2").await;
    assert!(!fixture.scalar::<bool>(PINNED, &session).await);
    assert_eq!(fixture.replies(), ["pinned 2", "unpinned 2"]);
    fixture.state.close().await;
}

#[tokio::test]
async fn pin_limit_applies_only_to_unpinned_sessions() {
    let limits = Limits {
        max_pinned: 1,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    fixture.seed(1, "", "").await;
    let other = fixture.seed(2, "", "").await;
    let message = context("");
    fixture.controller.pin(&message, "1").await;
    fixture.controller.pin(&message, "2").await;
    fixture.controller.pin(&message, "1").await;
    assert_eq!(
        fixture.replies(),
        ["pinned 1", "pinned_limit 1", "pinned 1"]
    );
    assert!(!fixture.scalar::<bool>(PINNED, &other).await);
    fixture.state.close().await;
}

#[tokio::test]
async fn failed_unpin_keeps_the_session_pinned_until_retried() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    let soon = Value::Integer(i64::MAX / 2);
    fixture.exec(CONTEXT_PART, vec![text(&session), soon]).await;
    let message = context("");
    fixture.controller.pin(&message, "1").await;
    let event =
        "BEFORE UPDATE OF expires_at ON session_context_parts WHEN NEW.expires_at IS NOT NULL";
    fixture
        .exec(&fail_trigger("pin_persistence", event), Vec::new())
        .await;
    fixture.controller.unpin(&message, "1").await;
    assert!(fixture.scalar::<bool>(PINNED, &session).await);
    let persistent = "SELECT expires_at IS NULL FROM session_context_parts WHERE session_id = ?1";
    assert!(fixture.scalar::<bool>(persistent, &session).await);
    fixture
        .exec("DROP TRIGGER pin_persistence", Vec::new())
        .await;
    fixture.controller.unpin(&message, "1").await;
    assert!(!fixture.scalar::<bool>(PINNED, &session).await);
    assert_eq!(
        fixture.replies(),
        ["pinned 1", "session_unavailable", "unpinned 1"]
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn new_session_is_created_and_activated() {
    let fixture = Fixture::open(LIMITS).await;
    let mut message = context(" thread1 ");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["new 1"]);
    assert!(SessionId::is_valid(&message.active_session_id));
    assert_eq!(message.session_origin_thread_id.as_deref(), Some("thread1"));
    let active = fixture.active().await;
    assert_eq!(active.as_deref(), Some(message.active_session_id.as_str()));
    let thread: String = fixture
        .scalar(
            "SELECT thread_id FROM session_metadata WHERE session_id = ?1",
            &message.active_session_id,
        )
        .await;
    assert_eq!(thread, "thread1");
    fixture.state.close().await;
}

#[tokio::test]
async fn new_session_prunes_oldest_unpinned_session_at_the_maximum_count() {
    let limits = Limits {
        max_count: 2,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let oldest = fixture.seed(1, "", "").await;
    let kept = fixture.seed(2, "", "").await;
    let mut message = context("");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["new 3"]);
    assert!(SessionId::is_valid(&message.active_session_id));
    assert_eq!(fixture.metadata_rows().await, 2);
    let tombstone: String = fixture
        .scalar(
            "SELECT state FROM session_deletion_tombstones WHERE session_id = ?1",
            &oldest,
        )
        .await;
    assert_eq!(tombstone, "deleted");
    let kept_exists: bool = fixture
        .scalar(
            "SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1)",
            &kept,
        )
        .await;
    assert!(kept_exists);
    fixture.state.close().await;
}

#[tokio::test]
async fn new_session_rejects_when_all_sessions_are_pinned_at_the_maximum_count() {
    let limits = Limits {
        max_count: 2,
        ..LIMITS
    };
    let fixture = Fixture::open(limits).await;
    let first = fixture.seed(1, "", "").await;
    let second = fixture.seed(2, "", "").await;
    fixture.controller.pin(&context(""), "1").await;
    fixture.controller.pin(&context(""), "2").await;
    let mut message = context("");
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["pinned 1", "pinned 2", "max_count 2"]);
    assert_eq!(message.active_session_id, "");
    assert_eq!(fixture.metadata_rows().await, 2);
    let first_exists: bool = fixture
        .scalar(
            "SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1)",
            &first,
        )
        .await;
    assert!(first_exists);
    let second_exists: bool = fixture
        .scalar(
            "SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1)",
            &second,
        )
        .await;
    assert!(second_exists);
    fixture.state.close().await;
}

#[tokio::test]
async fn failed_publication_leaves_no_session_behind() {
    let fixture = Fixture::open(LIMITS).await;
    let trigger = fail_trigger("catalog_down", "BEFORE INSERT ON session_catalog_index");
    fixture.exec(&trigger, Vec::new()).await;
    let mut message = context("thread");
    fixture.controller.create(&mut message).await;
    assert_eq!(message.active_session_id, "");
    assert_eq!(fixture.metadata_rows().await, 0);
    fixture.exec("DROP TRIGGER catalog_down", Vec::new()).await;
    fixture.controller.create(&mut message).await;
    assert_eq!(fixture.replies(), ["session_unavailable", "new 1"]);
    assert_eq!(fixture.metadata_rows().await, 1);
    fixture.state.close().await;
}

#[tokio::test]
async fn new_session_stays_unchanged_when_active_work_lock_is_busy() {
    for scope in [LockScope::Ask, LockScope::Draw, LockScope::Image] {
        let limits = Limits {
            max_count: 1,
            ..LIMITS
        };
        let fixture = Fixture::open(limits).await;
        let existing = fixture.seed(1, "t1", "").await;
        fixture.refuse(scope);
        let mut message = context("t2");
        fixture.controller.create(&mut message).await;
        assert!(fixture.replies().is_empty(), "{scope:?}");
        assert_eq!(message.active_session_id, "", "{scope:?}");
        assert_eq!(
            fixture.active().await.as_deref(),
            Some(existing.as_str()),
            "{scope:?}"
        );
        assert_eq!(fixture.metadata_rows().await, 1, "{scope:?}");
        fixture.state.close().await;
    }
}
