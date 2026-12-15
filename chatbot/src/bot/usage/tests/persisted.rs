use std::collections::BTreeMap;

use sqlitedb::rusqlite::types::Value;

use super::{Fixture, answer_mut, answer_reply, notice_reply, txt_artifact};
use crate::bot::usage::{Reply, Tokens};

const PERSISTED: &str = include_str!("../testdata/persisted_rows.json");
const TABLES: [&str; 4] = [
    "question_reply_outbox",
    "ai_usage_ledger",
    "session_deletion_tombstones",
    "session_thread_bindings",
];

fn answer_with_everything() -> Reply {
    let mut reply = answer_reply("answer-1", 15);
    reply.thread_id = "thread-a".to_owned();
    reply.thread_scope = 2;
    reply.rich_text = true;
    reply.reply_text = "  답변\n".to_owned();
    let answer = answer_mut(&mut reply);
    answer.storage_text = "stored answer".to_owned();
    answer.artifact = Some(txt_artifact("artifact body"));
    answer.tokens = Tokens {
        input: 10,
        output: 5,
        total: 15,
        cached_input: 3,
        reasoning_output: 2,
    };
    answer.model = "model-a".to_owned();
    answer.active_session_id = "session-a".to_owned();
    answer.session_thread_id = "session-thread-a".to_owned();
    answer.persona = "miku".to_owned();
    reply
}

fn session_reply(id: &str) -> Reply {
    let mut reply = answer_reply(id, 6);
    reply.thread_id = format!("thread-{id}");
    let answer = answer_mut(&mut reply);
    answer.active_session_id = format!("session-{}", &id[..1]);
    answer.storage_text = format!("{id} storage");
    answer.persona = "miku".to_owned();
    reply
}

async fn stage_all(fixture: &Fixture) {
    let mut blocked = answer_reply("blocked-1", 4);
    answer_mut(&mut blocked).artifact = Some(txt_artifact("blocked body"));
    let mut delivered = answer_reply("delivered-1", 0);
    let answer = answer_mut(&mut delivered);
    (answer.tokens.input, answer.tokens.output) = (3, 5);
    answer.artifact = Some(txt_artifact("delivered body"));
    answer.persona = "sosuke".to_owned();
    answer.image_prompt = true;
    let replies = [
        answer_with_everything(),
        notice_reply("notice-1", "notice"),
        answer_reply("zero-1", 0),
        blocked,
        delivered,
    ];
    for reply in replies {
        fixture.stage(reply).await.expect("stage");
    }
}

async fn seed_sessions(fixture: &Fixture) {
    for (seq, session) in (1..).zip(["session-a", "session-b", "session-c"]) {
        fixture
            .seed_session([session, "room-1", "user-1", ""], seq)
            .await;
    }
}

async fn stage_session_replies(fixture: &Fixture) {
    fixture
        .stage(session_reply("b-1"))
        .await
        .expect("stage b-1");
    fixture.delete_session("session-b").await;
    fixture
        .stage(session_reply("b-2"))
        .await
        .expect("stage b-2");
    fixture
        .stage(session_reply("c-1"))
        .await
        .expect("stage c-1");
    fixture.begin_deletion("session-c").await;
}

async fn run_operations(fixture: &Fixture) {
    seed_sessions(fixture).await;
    stage_all(fixture).await;
    stage_session_replies(fixture).await;
    for id in ["answer-1", "notice-1", "delivered-1", "zero-1"] {
        fixture.deliver(id).await.expect("deliver");
    }
    fixture.clear("answer-1").await.expect("clear");
    fixture.block("blocked-1").await.expect("block");
}

async fn dump(fixture: &Fixture, table: &'static str) -> Vec<String> {
    let columns = fixture
        .rows(
            "SELECT name FROM pragma_table_info(?1) ORDER BY cid",
            vec![Value::Text(table.to_owned())],
        )
        .await;
    let expressions: Vec<String> = columns
        .into_iter()
        .map(|row| match row.first() {
            Some(Value::Text(name)) if name.ends_with("_at") => {
                format!("CASE WHEN {name} IS NULL THEN 'NULL' ELSE 'set' END")
            }
            Some(Value::Text(name)) => format!("quote({name})"),
            other => panic!("unexpected column name {other:?}"),
        })
        .collect();
    let sql = format!(
        "SELECT {} FROM {table} ORDER BY 1",
        expressions.join(" || ',' || ")
    );
    fixture
        .rows(&sql, Vec::new())
        .await
        .into_iter()
        .map(|row| match row.into_iter().next() {
            Some(Value::Text(line)) => line,
            other => panic!("unexpected dump row {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn persisted_rows_match_recorded_schema() {
    let fixture = Fixture::open().await;
    run_operations(&fixture).await;
    let mut got = BTreeMap::new();
    for table in TABLES {
        got.insert(table.to_owned(), dump(&fixture, table).await);
    }
    let want: BTreeMap<String, Vec<String>> =
        serde_json::from_str(PERSISTED).expect("decode persisted rows");
    assert_eq!(got, want);
    fixture.state.close().await;
}
