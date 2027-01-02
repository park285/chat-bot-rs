mod command_migration;
mod draws;
mod properties;
mod reconciler;
mod retention;
mod usage;

use chatbot_features::types::date_only;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::{TempState, text};
use sqlitedb::rusqlite::types::Value;

use super::{DrawOperation, DrawRequest, Enforcer, Error, kst_today};
use chatbot_features::types::{RoomId, UserId};

const ROOM: &str = "draw-operation-room";
const USER: &str = "draw-operation-user";
const LEASE: Duration = Duration::from_mins(1);

struct Fixture {
    state: TempState,
    enforcer: Arc<Enforcer>,
}

impl Fixture {
    async fn open(limit: i64) -> Self {
        let state = TempState::open().await;
        let enforcer = Arc::new(Enforcer::new(Arc::clone(&state.db), limit));
        Self { state, enforcer }
    }

    async fn reserve(&self, request: DrawRequest) -> Result<DrawOperation, Error> {
        self.enforcer.reserve_draw(request, None).await
    }

    async fn usage(&self) -> i64 {
        self.enforcer
            .usage(USER, kst_today(SystemTime::now()))
            .await
            .expect("read usage")
    }

    async fn scalar<T: sqlitedb::rusqlite::types::FromSql + Send + 'static>(
        &self,
        sql: &'static str,
        args: Vec<Value>,
    ) -> T {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, sqlitedb::rusqlite::params_from_iter(args), |row| {
                        row.get(0)
                    })
                    .map_err(Error::sql("read test scalar"))
            })
            .await
            .expect("read scalar")
    }

    async fn exec(&self, sql: &str, args: Vec<Value>) -> usize {
        self.state
            .exec(sql, args)
            .await
            .expect("execute test statement")
    }

    async fn insert_draw(&self, draw: &Draw<'_>) {
        let terminal = matches!(draw.state, "reserved" | "provider_started");
        let terminal_at = if terminal {
            Value::Null
        } else {
            Value::Integer(now_ms())
        };
        self.exec(
            "INSERT INTO draw_operations (message_id, room_id, user_id, session_id, thread_id, thread_scope, quota_date, charged, remaining, state, claim_token, claim_expires_at, created_at, updated_at, terminal_at) VALUES (?1, ?2, ?3, '', '', 0, ?4, ?5, -1, ?6, 'draw-token', ?7, ?8, ?8, ?9)",
            vec![
                text(draw.message_id),
                text(ROOM),
                text(USER),
                text(&today()),
                Value::Integer(i64::from(draw.charged)),
                text(draw.state),
                Value::Integer(now_ms() + draw.expires_in_ms),
                Value::Integer(now_ms()),
                terminal_at,
            ],
        )
        .await;
    }

    async fn set_usage(&self, count: i64) {
        self.exec(
            "INSERT INTO image_quota_usage (user_id, used_date, usage_count) VALUES (?1, ?2, ?3) ON CONFLICT (user_id, used_date) DO UPDATE SET usage_count = excluded.usage_count",
            vec![text(USER), text(&today()), Value::Integer(count)],
        )
        .await;
    }

    async fn draw_state(&self, message_id: &str) -> String {
        self.scalar(
            "SELECT state FROM draw_operations WHERE message_id = ?1",
            vec![text(message_id)],
        )
        .await
    }

    async fn all_draw_states(&self) -> std::collections::HashMap<String, String> {
        self.state
            .db
            .read(|connection| {
                let mut stmt = connection
                    .prepare("SELECT message_id, state FROM draw_operations")
                    .map_err(Error::sql("prepare all draw states"))?;
                let rows = stmt
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .map_err(Error::sql("query all draw states"))?;
                rows.collect::<Result<std::collections::HashMap<_, _>, _>>()
                    .map_err(Error::sql("read all draw states"))
            })
            .await
            .expect("read all draw states")
    }

    async fn close(self) {
        drop(self.enforcer);
        self.state.close().await;
    }
}

struct Draw<'a> {
    message_id: &'a str,
    state: &'a str,
    charged: bool,
    expires_in_ms: i64,
}

fn request(message_id: &str) -> DrawRequest {
    DrawRequest {
        message_id: message_id.to_owned(),
        inbox_claim: None,
        room_id: RoomId::parse(ROOM),
        user_id: UserId::parse(USER),
        session_id: String::new(),
        requires_existing: false,
        session_thread: None,
        thread_id: None,
        thread_scope: 0,
        exempt: false,
        lease: LEASE,
    }
}

fn now_ms() -> i64 {
    unix_ms(SystemTime::now())
}

fn today() -> String {
    date_only(kst_today(SystemTime::now()))
}
