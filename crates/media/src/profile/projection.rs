mod error;
mod model;
pub(super) mod write;

use std::future::Future;
use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;

pub use error::ProjectionError;
pub use model::SearchSnapshot;
use write::ADVANCE_PROJECTION_HEAD;

const NEGATIVE_LOOKUP: &str = include_str!("queries/negative_lookup.sql");
const DELETE_NEGATIVE_QUERIES_BY_ROOM: &str =
    include_str!("queries/delete_negative_queries_by_room.sql");

pub trait ProjectionStore: Sync {
    fn negative_lookup(
        &self,
        room_id: &str,
        query: &str,
    ) -> impl Future<Output = Result<bool, ProjectionError>> + Send;

    fn write_through(
        &self,
        room_id: &str,
        snapshot: SearchSnapshot,
    ) -> impl Future<Output = Result<(), ProjectionError>> + Send;
}

#[derive(Clone)]
pub struct NicknameProjection {
    db: Arc<StateDb>,
}

fn scoped(room_id: &str, value: &str) -> Option<(String, String)> {
    let (room_id, value) = (room_id.trim(), value.trim());
    (!room_id.is_empty() && !value.is_empty()).then(|| (room_id.to_owned(), value.to_owned()))
}

impl NicknameProjection {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self { db }
    }

    async fn write<T, F>(&self, apply: F) -> Result<T, ProjectionError>
    where
        F: FnOnce(&Tx<'_>) -> Result<T, ProjectionError> + Send + 'static,
        T: Send + 'static,
    {
        self.db
            .write(WriteOptions::default(), apply)
            .await
            .map_err(ProjectionError::from_write)
    }

    pub async fn advance_head(
        &self,
        room_id: &str,
        source_log_id: i64,
    ) -> Result<(), ProjectionError> {
        let room_id = room_id.trim().to_owned();
        if room_id.is_empty() || source_log_id <= 0 {
            return Ok(());
        }
        self.write(move |tx| {
            tx.execute(
                ADVANCE_PROJECTION_HEAD,
                params![room_id, source_log_id, tx.now_ms()],
            )
            .map_err(ProjectionError::sql("advance projection head"))?;
            tx.execute(DELETE_NEGATIVE_QUERIES_BY_ROOM, [&room_id])
                .map_err(ProjectionError::sql(
                    "clear projection negatives on advance",
                ))?;
            Ok(())
        })
        .await
    }
}

impl ProjectionStore for NicknameProjection {
    async fn negative_lookup(&self, room_id: &str, query: &str) -> Result<bool, ProjectionError> {
        let Some((room_id, query)) = scoped(room_id, query) else {
            return Ok(false);
        };
        let now_ms = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                connection
                    .query_row(NEGATIVE_LOOKUP, params![room_id, query, now_ms], |row| {
                        row.get(0)
                    })
                    .map_err(ProjectionError::sql("nickname projection negative lookup"))
            })
            .await
    }

    async fn write_through(
        &self,
        room_id: &str,
        snapshot: SearchSnapshot,
    ) -> Result<(), ProjectionError> {
        let room_id = room_id.trim().to_owned();
        if room_id.is_empty() || !snapshot.complete {
            return Ok(());
        }
        self.write(move |tx| write::apply(tx, &room_id, &snapshot))
            .await
    }
}
