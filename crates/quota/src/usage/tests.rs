mod deletion;
mod lifecycle;
mod persisted;
mod plans;
mod prune;
mod validation;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_state::testsupport::{TempState, text};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::{FromSql, Value};
use sqlitedb::rusqlite::{self, params_from_iter};

use super::{
    Answer, Content, Error, QuestionSettlement, Reply, Repository, SettlementOptions, StoredReply,
    Tokens, begin_session_deletion, complete_session_deletion,
};
use chatbot_features::artifact::{self, Format, Prepared, Request};

const SEED_SESSION: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,thread_id,seq,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,0,0)";
const LEDGER_ROWS: &str = "SELECT count(*) FROM ai_usage_ledger WHERE canonical_message_id = ?1";
const OUTBOX_ROWS: &str =
    "SELECT count(*) FROM question_reply_outbox WHERE canonical_message_id = ?1";
const JULY_18_15H_UTC: u64 = 1_784_386_800;

fn july_eighteenth() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(JULY_18_15H_UTC)
}

struct Fixture {
    state: TempState,
    repo: Repository,
}

impl Fixture {
    async fn open() -> Self {
        let state = TempState::open().await;
        let repo = Repository::new(Arc::clone(&state.db)).with_clock(july_eighteenth);
        Self { state, repo }
    }

    async fn seed_session(&self, [session, room, user, thread]: [&str; 4], seq: i64) {
        let args = vec![
            text(session),
            text(room),
            text(user),
            text(thread),
            Value::Integer(seq),
        ];
        self.exec(SEED_SESSION, args).await;
    }

    async fn exec(&self, sql: &str, args: Vec<Value>) -> usize {
        self.state
            .exec(sql, args)
            .await
            .expect("run test statement")
    }

    async fn stage(&self, reply: Reply) -> Result<StoredReply, Error> {
        self.repo.stage_reply(reply, WriteOptions::default()).await
    }

    async fn settle(&self, id: &str, settlement: QuestionSettlement) -> Result<(), Error> {
        let options = SettlementOptions {
            claim: None,
            write: WriteOptions::default(),
        };
        self.repo.transition(id, settlement, options).await
    }

    async fn deliver(&self, id: &str) -> Result<(), Error> {
        self.settle(id, QuestionSettlement::Delivered).await
    }

    async fn block(&self, id: &str) -> Result<(), Error> {
        self.settle(id, QuestionSettlement::Blocked).await
    }

    async fn clear(&self, id: &str) -> Result<(), Error> {
        self.settle(id, QuestionSettlement::Cleared).await
    }

    async fn begin_deletion(&self, session: &str) {
        let session = session.to_owned();
        self.state
            .db
            .write(WriteOptions::default(), move |tx| {
                begin_session_deletion(tx, &session)
            })
            .await
            .expect("begin session deletion");
    }

    async fn delete_session(&self, session: &str) {
        let session = session.to_owned();
        self.state
            .db
            .write(WriteOptions::default(), move |tx| {
                begin_session_deletion(tx, &session)?;
                complete_session_deletion(tx, &session)
            })
            .await
            .expect("delete session");
    }

    async fn load(&self, id: &str) -> StoredReply {
        self.repo
            .load_reply(id)
            .await
            .expect("load reply")
            .expect("reply exists")
    }

    async fn daily_tokens(&self) -> u64 {
        self.repo
            .daily_usage("user-1")
            .await
            .expect("daily usage")
            .tokens
    }

    async fn scalar<T: FromSql + Send + 'static>(&self, sql: &'static str, id: &str) -> T {
        let id = id.to_owned();
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, [id], |row| row.get(0))
                    .map_err(Error::sql("read test scalar"))
            })
            .await
            .expect("read scalar")
    }

    async fn rows(&self, sql: &str, args: Vec<Value>) -> Vec<Vec<Value>> {
        let sql = sql.to_owned();
        self.state
            .db
            .read(move |connection| {
                let mut statement = connection.prepare(&sql).map_err(Error::sql("prepare"))?;
                let width = statement.column_count();
                let rows = statement
                    .query_map(params_from_iter(args), |row| {
                        (0..width)
                            .map(|index| row.get(index))
                            .collect::<rusqlite::Result<Vec<Value>>>()
                    })
                    .map_err(Error::sql("query"))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(Error::sql("read rows"))
            })
            .await
            .expect("read rows")
    }
}

fn answer_reply(id: &str, total: u64) -> Reply {
    Reply {
        canonical_message_id: id.to_owned(),
        user_id: "user-1".to_owned(),
        room_id: "room-1".to_owned(),
        thread_id: String::new(),
        thread_scope: 0,
        client_request_id: format!("request-{id}"),
        rich_text: false,
        reply_text: "reply".to_owned(),
        content: Content::Answer(Box::new(Answer {
            tokens: Tokens {
                total,
                ..Tokens::default()
            },
            ..Answer::default()
        })),
    }
}

fn notice_reply(id: &str, reply_text: &str) -> Reply {
    Reply {
        reply_text: reply_text.to_owned(),
        content: Content::Notice,
        ..answer_reply(id, 0)
    }
}

fn answer_mut(reply: &mut Reply) -> &mut Answer {
    match &mut reply.content {
        Content::Answer(answer) => answer,
        Content::Notice => panic!("reply is a notice"),
    }
}

fn answer_of(stored: &StoredReply) -> &Answer {
    stored
        .reply
        .content
        .answer()
        .expect("stored reply is an answer")
}

fn txt_artifact(content: &str) -> Prepared {
    artifact::prepare(&Request {
        format: Format::Txt,
        file_name: "answer.txt",
        language: "",
        content,
    })
    .expect("prepare artifact")
}
