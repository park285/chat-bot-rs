use std::assert_matches;
use std::sync::Arc;

use chatbot_session::{ThreadBinding, bind_reply_thread};
use chatbot_state::storage::webhook_inbox::{DeadResolution, resolve_dead};
use chatbot_state::testsupport::text;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use time::Month;

use super::{
    Fixture, LEDGER_ROWS, OUTBOX_ROWS, answer_mut, answer_of, answer_reply, notice_reply,
    txt_artifact,
};
use crate::usage::{Content, Error, Reply, ReplyState, Repository, Tokens};

const BINDING: &str =
    "SELECT session_id || ':' || binding_kind FROM session_thread_bindings WHERE thread_id = ?1";
const DEAD_INBOX: &str = "INSERT INTO iris_webhook_inbox (scope, id, message_id, ordering_key, payload, status, attempts, terminal_at, terminal_reason, available_at, created_at, updated_at) VALUES ('chatbotrs', 1, ?1, 'room-dead', '{}', 'manual_review', 6, ?2, 'permanent failure', ?2, ?2, ?2)";
const DEAD_METADATA: &str = "INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, last_error) VALUES (1, 'permanent failure')";
const UNRESERVED_REPLY: &str = "INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, state, created_at) VALUES ('unreserved', 'user-1', 'room-1', '', 0, 'request-unreserved', 'reply', '', 0, 0, 2, 0, 0, 'retention-model', 'staged', 0)";

async fn stage_delivered(fixture: &Fixture, id: &str, total: u64) {
    fixture.stage(answer_reply(id, total)).await.expect("stage");
    fixture.deliver(id).await.expect("deliver");
}

#[tokio::test]
async fn delivered_usage_counts_once_on_the_kst_day() {
    let fixture = Fixture::open().await;
    stage_delivered(&fixture, "message:1", 12).await;
    stage_delivered(&fixture, "message:1", 99).await;
    let usage = fixture.repo.daily_usage("user-1").await.expect("usage");
    assert_eq!(usage.tokens, 12);
    assert_eq!(
        (usage.used_date.month(), usage.used_date.day()),
        (Month::July, 19)
    );
    for count in [0, -1] {
        let rejected = fixture
            .state
            .exec(
                "INSERT INTO ai_usage_ledger (canonical_message_id, user_id, used_date, token_count, state, created_at) VALUES ('raw', 'user-1', '2026-07-19', ?1, 'pending', 0)",
                vec![Value::Integer(count)],
            )
            .await;
        assert!(rejected.is_err(), "token count {count} accepted");
    }
    fixture.state.close().await;
}

fn exact_reply() -> Reply {
    let mut reply = answer_reply("message:1", 0);
    reply.reply_text = "  exact reply\n".to_owned();
    reply.thread_id = "thread-original".to_owned();
    reply.thread_scope = 2;
    let answer = answer_mut(&mut reply);
    answer.storage_text = "stored exact reply".to_owned();
    answer.artifact = Some(txt_artifact("artifact body"));
    answer.tokens = Tokens {
        input: 10,
        output: 5,
        total: 15,
        cached_input: 3,
        reasoning_output: 2,
    };
    answer.model = "model-a".to_owned();
    answer.active_session_id = "session-original".to_owned();
    answer.session_thread_id = "session-thread-original".to_owned();
    answer.persona = "miku".to_owned();
    reply
}

fn conflicting_reply() -> Reply {
    let mut reply = answer_reply("message:1", 999);
    reply.reply_text = "different".to_owned();
    reply.thread_id = "thread-other".to_owned();
    let answer = answer_mut(&mut reply);
    answer.active_session_id = "session-other".to_owned();
    answer.artifact = Some(txt_artifact("other body"));
    answer.persona = "sosuke".to_owned();
    reply
}

#[tokio::test]
async fn first_stage_wins_and_usage_counts_after_delivery() {
    let fixture = Fixture::open().await;
    let owner = [
        "session-original",
        "room-1",
        "user-1",
        "session-thread-original",
    ];
    fixture.seed_session(owner, 1).await;
    let staged = fixture.stage(exact_reply()).await.expect("stage");
    assert_eq!(
        (staged.state, &staged.reply),
        (ReplyState::Staged, &exact_reply())
    );
    let binding: String = fixture.scalar(BINDING, "thread-original").await;
    assert_eq!(binding, "session-original:implicit_reply");
    let restaged = fixture.stage(conflicting_reply()).await.expect("restage");
    assert_eq!(restaged, staged);
    assert_eq!(fixture.daily_tokens().await, 0);
    fixture.deliver("message:1").await.expect("deliver");
    assert_eq!(fixture.daily_tokens().await, 15);
    let delivered = fixture.load("message:1").await;
    assert_eq!(delivered.state, ReplyState::Delivered);
    assert_eq!(delivered.reply, exact_reply());
    fixture.clear("message:1").await.expect("clear");
    fixture.clear("message:1").await.expect("clear again");
    let cleared = fixture.load("message:1").await;
    let answer = answer_of(&cleared);
    assert_eq!(cleared.state, ReplyState::Finalized);
    assert_eq!(cleared.reply.reply_text, "[finalized]");
    assert_eq!(
        (
            answer.storage_text.as_str(),
            answer.model.as_str(),
            answer.persona.as_str()
        ),
        ("", "", "")
    );
    assert_eq!(answer.artifact, None);
    assert_eq!(answer.session_thread_id, "session-thread-original");
    assert_eq!(fixture.daily_tokens().await, 15);
    fixture.state.close().await;
}

#[tokio::test]
async fn blocked_reply_stays_blocked_and_refuses_delivery() {
    let fixture = Fixture::open().await;
    let mut reply = answer_reply("message:blocked-1", 4);
    answer_mut(&mut reply).artifact = Some(txt_artifact("blocked body"));
    fixture.stage(reply).await.expect("stage");
    fixture.block("message:blocked-1").await.expect("block");
    fixture
        .block("message:blocked-1")
        .await
        .expect("block again");
    let blocked = fixture.load("message:blocked-1").await;
    assert_eq!(blocked.state, ReplyState::Blocked);
    assert_eq!(answer_of(&blocked).artifact, None);
    let refused = fixture.deliver("message:blocked-1").await;
    assert_matches!(
        refused,
        Err(Error::Transition {
            state: Some(ReplyState::Blocked),
            ..
        }),
    );
    let cleared = fixture.clear("message:blocked-1").await;
    assert_matches!(
        cleared,
        Err(Error::Transition {
            state: Some(ReplyState::Blocked),
            ..
        }),
    );
    let missing = fixture.block("message:missing").await;
    assert_matches!(missing, Err(Error::Transition { state: None, .. }));
    assert_eq!(fixture.daily_tokens().await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn first_notice_wins_over_a_later_answer() {
    let fixture = Fixture::open().await;
    let notice = notice_reply("message:notice", "durable preparation notice");
    fixture.stage(notice.clone()).await.expect("stage notice");
    let mut answer = answer_reply("message:notice", 19);
    answer.client_request_id = "request-later".to_owned();
    answer_mut(&mut answer).model = "later-model".to_owned();
    let winner = fixture.stage(answer).await.expect("restage");
    assert_eq!(winner.reply, notice);
    fixture.deliver("message:notice").await.expect("deliver");
    fixture.clear("message:notice").await.expect("clear");
    let cleared = fixture.load("message:notice").await;
    assert_eq!(cleared.state, ReplyState::Finalized);
    assert_eq!(cleared.reply.content, Content::Notice);
    assert_eq!(
        fixture.scalar::<i64>(LEDGER_ROWS, "message:notice").await,
        0
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn thread_binding_conflict_rolls_back_the_stage() {
    let fixture = Fixture::open().await;
    fixture
        .seed_session(["session-first", "room-conflict", "user-conflict", ""], 1)
        .await;
    fixture
        .seed_session(["session-second", "room-conflict", "user-conflict", ""], 2)
        .await;
    let binding = ThreadBinding {
        room_id: "room-conflict".to_owned(),
        user_id: "user-conflict".to_owned(),
        thread_id: "thread-conflict".to_owned(),
        session_id: "session-first".to_owned(),
    };
    fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            bind_reply_thread(tx, &binding)
        })
        .await
        .expect("bind first session");
    let mut reply = answer_reply("message:conflict", 11);
    reply.room_id = "room-conflict".to_owned();
    reply.user_id = "user-conflict".to_owned();
    reply.thread_id = "thread-conflict".to_owned();
    answer_mut(&mut reply).active_session_id = "session-second".to_owned();
    let error = fixture.stage(reply).await.expect_err("binding conflict");
    assert_matches!(
        error,
        Error::Binding(source) if source.is_thread_binding_permanent(),
        "{error}",
    );
    assert_eq!(
        fixture.scalar::<i64>(OUTBOX_ROWS, "message:conflict").await,
        0
    );
    assert_eq!(
        fixture.scalar::<i64>(LEDGER_ROWS, "message:conflict").await,
        0
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn reply_format_survives_restaging() {
    let fixture = Fixture::open().await;
    for rich_text in [false, true] {
        let id = format!("format:{rich_text}");
        let mut reply = answer_reply(&id, 0);
        reply.reply_text = "# 제목\n**원문**".to_owned();
        reply.rich_text = rich_text;
        fixture.stage(reply.clone()).await.expect("stage");
        let changed = Reply {
            rich_text: !rich_text,
            reply_text: "changed".to_owned(),
            client_request_id: "changed".to_owned(),
            ..reply.clone()
        };
        assert_eq!(fixture.stage(changed).await.expect("restage").reply, reply);
        let fresh = Repository::new(Arc::clone(&fixture.state.db));
        let loaded = fresh.load_reply(&id).await.expect("load").expect("exists");
        assert_eq!(loaded.reply, reply);
    }
    fixture.state.close().await;
}

#[tokio::test]
async fn delivery_fails_closed_without_a_reservation() {
    let fixture = Fixture::open().await;
    fixture.exec(UNRESERVED_REPLY, Vec::new()).await;
    let error = fixture
        .deliver("unreserved")
        .await
        .expect_err("missing reservation");
    assert_matches!(error, Error::ReservationMissing, "{error}");
    assert_eq!(fixture.load("unreserved").await.state, ReplyState::Staged);
    fixture.state.close().await;
}

#[tokio::test]
async fn zero_usage_reply_finishes_without_a_ledger_row() {
    let fixture = Fixture::open().await;
    let staged = fixture.stage(answer_reply("zero", 0)).await.expect("stage");
    assert_eq!(answer_of(&staged).tokens, Tokens::default());
    fixture.deliver("zero").await.expect("deliver");
    fixture.deliver("zero").await.expect("deliver again");
    fixture.clear("zero").await.expect("clear");
    let cleared = fixture.load("zero").await;
    assert_eq!(cleared.state, ReplyState::Finalized);
    assert_eq!(cleared.reply.reply_text, "[finalized]");
    assert_eq!(fixture.scalar::<i64>(LEDGER_ROWS, "zero").await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn dead_resolution_blocks_a_staged_reply() {
    let fixture = Fixture::open().await;
    let mut reply = answer_reply("message:dead", 9);
    reply.reply_text = "retained answer".to_owned();
    answer_mut(&mut reply).storage_text = "retained storage".to_owned();
    fixture.stage(reply.clone()).await.expect("stage");
    fixture
        .exec(DEAD_INBOX, vec![text("message:dead"), Value::Integer(1)])
        .await;
    fixture.exec(DEAD_METADATA, Vec::new()).await;
    let resolution = resolve_dead(&fixture.state.db, &[1], "operator", false)
        .await
        .expect("resolve dead");
    let want = DeadResolution {
        target_rows: 1,
        newly_resolved_rows: 1,
        newly_blocked_rows: 1,
        rows_without_outbox: 0,
    };
    assert_eq!(resolution, want);
    let blocked = fixture.load("message:dead").await;
    assert_eq!(blocked.state, ReplyState::Blocked);
    assert_eq!(blocked.reply.reply_text, reply.reply_text);
    assert_eq!(answer_of(&blocked).storage_text, "retained storage");
    fixture.state.close().await;
}

#[tokio::test]
async fn abandoned_stage_replays_to_a_single_reservation() {
    let fixture = Fixture::open().await;
    let repo = fixture.repo.clone();
    let abandoned = tokio::spawn(async move {
        repo.stage_reply(answer_reply("replayed", 5), WriteOptions::default())
            .await
    });
    abandoned.abort();
    drop(abandoned.await);
    let replayed = fixture
        .stage(answer_reply("replayed", 5))
        .await
        .expect("replay");
    assert_eq!(replayed.state, ReplyState::Staged);
    assert_eq!(fixture.scalar::<i64>(OUTBOX_ROWS, "replayed").await, 1);
    assert_eq!(fixture.scalar::<i64>(LEDGER_ROWS, "replayed").await, 1);
    fixture.deliver("replayed").await.expect("deliver");
    assert_eq!(fixture.daily_tokens().await, 5);
    fixture.state.close().await;
}

#[tokio::test]
async fn delivery_and_clear_require_matching_ownership_and_token_evidence() {
    for mismatch in [
        "UPDATE ai_usage_ledger SET token_count = 38",
        "UPDATE ai_usage_ledger SET user_id='other'",
    ] {
        let fixture = Fixture::open().await;
        fixture
            .stage(answer_reply("guarded", 37))
            .await
            .expect("stage");
        fixture.exec(mismatch, vec![]).await;
        assert_matches!(
            fixture.deliver("guarded").await,
            Err(Error::ReservationMissing)
        );
        assert_eq!(fixture.load("guarded").await.state, ReplyState::Staged);
        fixture
            .exec(
                "UPDATE ai_usage_ledger SET token_count=37, user_id='user-1'",
                vec![],
            )
            .await;
        fixture.deliver("guarded").await.expect("consistent");
        fixture.exec(mismatch, vec![]).await;
        assert!(fixture.clear("guarded").await.is_err());
        assert_eq!(fixture.load("guarded").await.state, ReplyState::Delivered);
        fixture.state.close().await;
    }
}
