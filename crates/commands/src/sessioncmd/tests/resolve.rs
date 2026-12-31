use chatbot_quota::usage::Error as ReplyError;
use chatbot_session::SessionOwner;
use std::assert_matches;

use super::{Fixture, LIMITS, ROOM, USER, context};
use crate::sessioncmd::Error;

async fn select(fixture: &Fixture, session_id: &str) {
    let owner = SessionOwner::new(ROOM, USER);
    let catalog = &fixture.controller.stores.catalog;
    catalog
        .set_active_session(owner, session_id, None)
        .await
        .expect("select session");
}

#[tokio::test]
async fn thread_metadata_wins_over_the_room_selection() {
    let fixture = Fixture::open(LIMITS).await;
    let threaded = fixture.seed(1, "webhook-thread", "").await;
    let selected = fixture.seed(2, "", "").await;
    select(&fixture, &selected).await;
    let snapshot = fixture
        .controller
        .snapshot_target(&context("webhook-thread"))
        .await
        .expect("snapshot");
    assert_eq!(snapshot.active_session_id, threaded);
    assert_eq!(
        snapshot.session_origin_thread_id.as_deref(),
        Some("webhook-thread")
    );
    assert_eq!(fixture.active().await.as_deref(), Some(selected.as_str()));
    fixture.state.close().await;
}

#[tokio::test]
async fn root_messages_use_the_room_selection() {
    let fixture = Fixture::open(LIMITS).await;
    let selected = fixture.seed(1, "origin-thread", "").await;
    fixture.seed(2, "", "").await;
    select(&fixture, &selected).await;
    let snapshot = fixture
        .controller
        .snapshot_target(&context(""))
        .await
        .expect("snapshot");
    assert_eq!(snapshot.active_session_id, selected);
    assert_eq!(
        snapshot.session_origin_thread_id.as_deref(),
        Some("origin-thread")
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn an_expired_root_selection_resolves_to_no_session() {
    let fixture = Fixture::open(LIMITS).await;
    let expired = fixture.seed(1, "", "").await;
    fixture
        .exec(
            "UPDATE session_catalog_active SET expires_at = 1 WHERE session_id = ?1",
            vec![chatbot_state::testsupport::text(&expired)],
        )
        .await;
    let snapshot = fixture
        .controller
        .snapshot_target(&context(""))
        .await
        .expect("snapshot");
    assert_eq!(snapshot.active_session_id, "");
    assert_eq!(fixture.metadata_rows().await, 1);
    assert_eq!(fixture.active().await, None);
    fixture.state.close().await;
}

#[tokio::test]
async fn a_session_being_deleted_is_not_restored() {
    let fixture = Fixture::open(LIMITS).await;
    let threaded = fixture.seed(1, "thread-guard", "").await;
    let selected = fixture.seed(2, "", "").await;
    select(&fixture, &selected).await;
    fixture.begin_deletion(&threaded).await;
    let error = fixture
        .controller
        .snapshot_target(&context("thread-guard"))
        .await
        .expect_err("guarded");
    assert_matches!(
        error,
        Error::Replies(ReplyError::SessionDeletionInProgress),
        "{error}"
    );
    assert_eq!(fixture.active().await.as_deref(), Some(selected.as_str()));
    fixture.state.close().await;
}

#[tokio::test]
async fn snapshot_never_creates_a_session() {
    let fixture = Fixture::open(LIMITS).await;
    for thread in ["fresh-thread", ""] {
        let snapshot = fixture.controller.snapshot_target(&context(thread)).await;
        assert_eq!(snapshot.expect("snapshot").active_session_id, "");
    }
    assert_eq!(fixture.metadata_rows().await, 0);
    assert_eq!(fixture.active().await, None);
    fixture.state.close().await;
}

#[tokio::test]
async fn question_scope_prefers_the_observed_thread() {
    let fixture = Fixture::open(LIMITS).await;
    let observed = fixture.seed(1, "observed", "").await;
    let mut message = context("outbound");
    message.observed_thread_id = "observed".to_owned();
    message.chat_log_id = "new-message".to_owned();
    fixture
        .controller
        .resolve_question_session(&mut message)
        .await
        .expect("resolve");
    assert_eq!(message.active_session_id, observed);
    fixture.state.close().await;
}

#[tokio::test]
async fn question_scope_needs_a_thread_or_root_identity() {
    let fixture = Fixture::open(LIMITS).await;
    let mut message = context("");
    message.thread_from_chat_log_graft = true;
    message.thread_id = "grafted".to_owned();
    let error = fixture
        .controller
        .resolve_question_session(&mut message)
        .await
        .expect_err("no identity");
    assert_matches!(error, Error::MissingThreadIdentity, "{error}");
    assert_eq!(fixture.metadata_rows().await, 0);
    fixture.state.close().await;
}
