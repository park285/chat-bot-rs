use chatbot_features::types::LockScope;
use chatbot_quota::usage::{Answer, Content, Error as ReplyError, Reply, ReplyState, Tokens};
use chatbot_session::SessionOwner;
use sqlitedb::WriteOptions;
use std::assert_matches;

use super::{Fixture, LIMITS, ROOM, USER, context, fail_trigger};
use crate::sessioncmd::delete::{MAX_DELETE_SEQS, parse_delete_seqs};

const TOMBSTONE: &str = "SELECT state FROM session_deletion_tombstones WHERE session_id = ?1";

fn session_reply(session_id: &str) -> Reply {
    Reply {
        canonical_message_id: format!("message:{session_id}"),
        user_id: USER.to_owned(),
        room_id: ROOM.to_owned(),
        thread_id: "thread".to_owned(),
        thread_scope: 2,
        client_request_id: "request".to_owned(),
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

pub(super) async fn stage(fixture: &Fixture, session_id: &str) {
    let replies = &fixture.controller.stores.replies;
    replies
        .stage_reply(session_reply(session_id), WriteOptions::default())
        .await
        .expect("stage reply");
}

async fn listed(fixture: &Fixture) -> usize {
    let owner = SessionOwner::new(ROOM, USER);
    let catalog = &fixture.controller.stores.catalog;
    catalog.list_sessions(owner, 10).await.expect("list").len()
}

async fn reply_state(fixture: &Fixture, session_id: &str) -> ReplyState {
    let id = format!("message:{session_id}");
    let replies = &fixture.controller.stores.replies;
    replies
        .load_reply(&id)
        .await
        .expect("load")
        .expect("exists")
        .state
}

#[tokio::test]
async fn delete_removes_the_session_and_cancels_its_replies() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    stage(&fixture, &session).await;
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.replies(), ["deleted 1"]);
    assert_eq!(fixture.metadata_rows().await, 0);
    assert_eq!(listed(&fixture).await, 0);
    assert_eq!(
        fixture.scalar::<String>(TOMBSTONE, &session).await,
        "deleted"
    );
    assert_eq!(reply_state(&fixture, &session).await, ReplyState::Canceled);
    let replies = &fixture.controller.stores.replies;
    let allowed = replies.check_session_reply_allowed(&session).await;
    assert_matches!(allowed, Err(ReplyError::SessionDeleted));
    fixture.state.close().await;
}

#[tokio::test]
async fn delete_reports_every_number_in_order() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.seed(1, "", "").await;
    fixture.seed(2, "", "").await;
    fixture.controller.delete(&context(""), "2 99 1 2").await;
    assert_eq!(
        fixture.replies(),
        ["deleted 2\nsession_not_found\ndeleted 1"]
    );
    assert_eq!(fixture.metadata_rows().await, 0);
    fixture.state.close().await;
}

#[test]
fn delete_numbers_are_positive_unique_and_bounded() {
    assert_eq!(parse_delete_seqs(" 3 1 3 "), Some(vec![3, 1]));
    let too_many = (1..=MAX_DELETE_SEQS + 1)
        .map(|seq| seq.to_string())
        .collect::<Vec<_>>();
    let at_limit = too_many[..MAX_DELETE_SEQS].join(" ");
    assert_eq!(
        parse_delete_seqs(&at_limit).map(|seqs| seqs.len()),
        Some(MAX_DELETE_SEQS)
    );
    for invalid in ["", "abc", "0", "1 -2", &too_many.join(" ")] {
        assert_eq!(parse_delete_seqs(invalid), None, "{invalid:?}");
    }
}

#[tokio::test]
async fn invalid_delete_input_is_rejected_before_locking() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.controller.delete(&context(""), "1 abc").await;
    assert_eq!(fixture.replies(), ["invalid_number"]);
    assert_eq!(fixture.locks(), []);
    fixture.state.close().await;
}

#[tokio::test]
async fn failed_delete_changes_nothing_and_can_be_retried() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    stage(&fixture, &session).await;
    let trigger = fail_trigger("metadata_down", "BEFORE DELETE ON session_metadata");
    fixture.exec(&trigger, Vec::new()).await;
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.metadata_rows().await, 1);
    assert_eq!(listed(&fixture).await, 1);
    let tombstones = "SELECT count(*) FROM session_deletion_tombstones WHERE session_id = ?1";
    assert_eq!(fixture.scalar::<i64>(tombstones, &session).await, 0);
    assert_eq!(reply_state(&fixture, &session).await, ReplyState::Staged);
    fixture.exec("DROP TRIGGER metadata_down", Vec::new()).await;
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.replies(), ["delete_retry_required", "deleted 1"]);
    assert_eq!(fixture.metadata_rows().await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn delete_finishes_a_deletion_left_pending() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    fixture.begin_deletion(&session).await;
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.replies(), ["deleted 1"]);
    assert_eq!(
        fixture.scalar::<String>(TOMBSTONE, &session).await,
        "deleted"
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn busy_session_is_kept_for_a_later_retry() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    fixture.refuse(LockScope::Ask);
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.replies(), ["delete_retry_required"]);
    assert_eq!(fixture.metadata_rows().await, 1);
    assert!(fixture.locks().contains(&(LockScope::Ask, session)));
    fixture.state.close().await;
}

#[tokio::test]
async fn delete_waits_for_draw_ownership_to_end() {
    let fixture = Fixture::open(LIMITS).await;
    let session = fixture.seed(1, "", "").await;
    fixture.refuse(LockScope::Draw);
    fixture.controller.delete(&context(""), "1").await;
    assert_eq!(fixture.replies(), ["delete_retry_required"]);
    assert_eq!(fixture.metadata_rows().await, 1);
    assert!(fixture.locks().contains(&(LockScope::Draw, session)));
    fixture.state.close().await;
}
