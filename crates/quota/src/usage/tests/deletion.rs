use sqlitedb::WriteOptions;
use std::assert_matches;

use super::{Fixture, LEDGER_ROWS, answer_mut, answer_of, answer_reply};
use crate::usage::{
    Error, Reply, ReplyState, Tokens, begin_session_deletion, complete_session_deletion,
};

const SESSION: &str = "session-delete";
const OUTBOX: &str = "SELECT * FROM question_reply_outbox WHERE active_session_id = ?1 ORDER BY canonical_message_id";
const LEDGER: &str = "SELECT ledger.* FROM ai_usage_ledger AS ledger JOIN question_reply_outbox AS reply USING (canonical_message_id) WHERE reply.active_session_id = ?1 ORDER BY canonical_message_id";

fn session_reply(id: &str, session: &str) -> Reply {
    let mut reply = answer_reply(id, 0);
    reply.room_id = "room-session-delete".to_owned();
    reply.user_id = "user-session-delete".to_owned();
    reply.thread_id = format!("thread:{session}");
    reply.thread_scope = 2;
    reply.reply_text = "private answer".to_owned();
    let answer = answer_mut(&mut reply);
    answer.storage_text = "private stored answer".to_owned();
    answer.tokens = Tokens {
        input: 4,
        output: 6,
        total: 10,
        cached_input: 1,
        reasoning_output: 2,
    };
    answer.model = "model-private".to_owned();
    answer.active_session_id = session.to_owned();
    answer.session_thread_id = "session-thread".to_owned();
    answer.persona = "sosuke".to_owned();
    reply
}

async fn open(session: &str) -> Fixture {
    let fixture = Fixture::open().await;
    let owner = [session, "room-session-delete", "user-session-delete", ""];
    fixture.seed_session(owner, 1).await;
    fixture
}

async fn stage_every_state(fixture: &Fixture, session: &str) -> [String; 3] {
    let ids = ["staged", "delivered", "blocked"].map(|state| format!("{session}:{state}"));
    for id in &ids {
        fixture
            .stage(session_reply(id, session))
            .await
            .expect("stage");
    }
    fixture.deliver(&ids[1]).await.expect("deliver");
    fixture.block(&ids[2]).await.expect("block");
    ids
}

async fn snapshot(
    fixture: &Fixture,
    session: &str,
) -> [Vec<Vec<sqlitedb::rusqlite::types::Value>>; 2] {
    let args = || vec![chatbot_state::testsupport::text(session)];
    [
        fixture.rows(OUTBOX, args()).await,
        fixture.rows(LEDGER, args()).await,
    ]
}

async fn deletion(fixture: &Fixture, step: &'static str, session: &str) -> Result<(), Error> {
    let session = session.to_owned();
    fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| match step {
            "begin" => begin_session_deletion(tx, &session),
            _ => complete_session_deletion(tx, &session),
        })
        .await
        .map_err(Error::from_write)
}

#[tokio::test]
async fn prepare_preserves_and_commit_scrubs_every_reply_state() {
    let fixture = open(SESSION).await;
    let ids = stage_every_state(&fixture, SESSION).await;
    let before = snapshot(&fixture, SESSION).await;
    deletion(&fixture, "begin", SESSION).await.expect("begin");
    deletion(&fixture, "begin", SESSION)
        .await
        .expect("prepare again");
    assert_eq!(snapshot(&fixture, SESSION).await, before);
    let refused = fixture.stage(session_reply("late", SESSION)).await;
    assert_matches!(refused, Err(Error::SessionDeletionInProgress));
    let allowed = fixture.repo.check_session_reply_allowed(SESSION).await;
    assert_matches!(allowed, Err(Error::SessionDeletionInProgress));
    deletion(&fixture, "complete", SESSION)
        .await
        .expect("complete");
    deletion(&fixture, "complete", SESSION)
        .await
        .expect("commit again");
    for id in &ids {
        assert_scrubbed(&fixture, id).await;
    }
    fixture.state.close().await;
}

async fn assert_scrubbed(fixture: &Fixture, id: &str) {
    let stored = fixture.load(id).await;
    let answer = answer_of(&stored);
    assert_eq!(stored.state, ReplyState::Canceled, "{id}");
    assert_eq!(stored.reply.reply_text, "[canceled]", "{id}");
    assert_eq!(
        (stored.reply.thread_id.as_str(), stored.reply.thread_scope),
        ("", 0)
    );
    assert_eq!(
        (
            answer.storage_text.as_str(),
            answer.model.as_str(),
            answer.persona.as_str()
        ),
        ("", "", "")
    );
    assert_eq!(answer.session_thread_id, "");
    assert_eq!(answer.tokens, Tokens::default(), "{id}");
}

#[tokio::test]
async fn staging_after_deletion_records_a_canceled_reply_without_usage() {
    let fixture = Fixture::open().await;
    deletion(&fixture, "begin", "session-deleted")
        .await
        .expect("begin");
    deletion(&fixture, "complete", "session-deleted")
        .await
        .expect("complete");
    let allowed = fixture
        .repo
        .check_session_reply_allowed("session-deleted")
        .await;
    assert_matches!(allowed, Err(Error::SessionDeleted));
    let staged = fixture
        .stage(session_reply("after-delete", "session-deleted"))
        .await
        .expect("stage");
    assert_eq!(staged.state, ReplyState::Canceled);
    assert_eq!(staged.reply.reply_text, "[canceled]");
    assert_eq!(answer_of(&staged).storage_text, "");
    assert_eq!(answer_of(&staged).persona, "");
    assert_eq!(answer_of(&staged).tokens.total, 0);
    assert_eq!(fixture.scalar::<i64>(LEDGER_ROWS, "after-delete").await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn completion_requires_a_begun_deletion() {
    let fixture = Fixture::open().await;
    let error = deletion(&fixture, "complete", "never-prepared")
        .await
        .expect_err("missing");
    assert_matches!(error, Error::TombstoneMissing, "{error}");
    fixture
        .repo
        .check_session_reply_allowed("")
        .await
        .expect("blank session");
    fixture.state.close().await;
}
