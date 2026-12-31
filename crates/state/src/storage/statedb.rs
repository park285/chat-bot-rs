use std::path::PathBuf;
use std::time::Duration;

use sqlitedb::rusqlite::{self, OptionalExtension};
use sqlitedb::{Attached, Db, DbPath, Migration, Options, Role, WriteError, WriteOptions};
use thiserror::Error;

pub use chatbot_platform::sqlite::{
    StateDb, Tx, duration_ms, from_unix_ms, is_constraint, is_trigger_rejection, is_unique, unix_ms,
};

mod rehearsal;
pub use rehearsal::rehearse;

#[cfg(test)]
mod tests;

const READ_CONNECTIONS: usize = 4;
const CONNECTION_MAX_IDLE: Duration = Duration::from_secs(30);
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const JOURNAL_SIZE_LIMIT: i64 = 64 << 20;
const CHECKPOINT_INTERVAL: Duration = Duration::from_mins(5);

const MIGRATIONS: [(&str, &str); 15] = [
    (
        "0001_baseline.sql",
        include_str!("statedb/migrations/0001_baseline.sql"),
    ),
    (
        "0002_question_reply_outbox_active_session.sql",
        include_str!("statedb/migrations/0002_question_reply_outbox_active_session.sql"),
    ),
    (
        "0003_rename_scope_chatbotrs.sql",
        include_str!("statedb/migrations/0003_rename_scope_chatbotrs.sql"),
    ),
    (
        "0004_normalize_draw_image_context.sql",
        include_str!("statedb/migrations/0004_normalize_draw_image_context.sql"),
    ),
    (
        "0005_emoticon_packs.sql",
        include_str!("statedb/migrations/0005_emoticon_packs.sql"),
    ),
    (
        "0006_question_reply_outbox_persona.sql",
        include_str!("statedb/migrations/0006_question_reply_outbox_persona.sql"),
    ),
    (
        "0007_emoticon_command_replies.sql",
        include_str!("statedb/migrations/0007_emoticon_command_replies.sql"),
    ),
    (
        "0008_summary_deliveries.sql",
        include_str!("statedb/migrations/0008_summary_deliveries.sql"),
    ),
    (
        "0009_inbox_command_effect.sql",
        include_str!("statedb/migrations/0009_inbox_command_effect.sql"),
    ),
    (
        "0010_mention_active_expiration.sql",
        include_str!("statedb/migrations/0010_mention_active_expiration.sql"),
    ),
    (
        "0011_session_activation_revision.sql",
        include_str!("statedb/migrations/0011_session_activation_revision.sql"),
    ),
    (
        "0012_session_pruning.sql",
        include_str!("statedb/migrations/0012_session_pruning.sql"),
    ),
    (
        "0013_summary_notices.sql",
        include_str!("statedb/migrations/0013_summary_notices.sql"),
    ),
    (
        "0014_admin_audit_indexes.sql",
        include_str!("statedb/migrations/0014_admin_audit_indexes.sql"),
    ),
    (
        "0015_drop_unused_legacy_tables.sql",
        include_str!("statedb/migrations/0015_drop_unused_legacy_tables.sql"),
    ),
];

const RECORD_FRESH_ORIGIN_SQL: &str = include_str!("statedb/queries/record_fresh_origin.sql");
const READ_ORIGIN_SQL: &str = include_str!("statedb/queries/read_origin.sql");
const PREDATES_DRAW_SCOPES_SQL: &str = include_str!("statedb/queries/predates_draw_scopes.sql");

const UNCONVERTED_DRAWS: &str = "draw images are not converted by migration 0004; open this database once with ChatBotRs 1.0.63";

pub const fn options() -> Options {
    Options {
        read_connections: READ_CONNECTIONS,
        connection_max_idle: CONNECTION_MAX_IDLE,
        busy_timeout: BUSY_TIMEOUT,
        journal_size_limit: JOURNAL_SIZE_LIMIT,
        checkpoint_interval: CHECKPOINT_INTERVAL,
    }
}

pub fn migrations() -> Vec<Migration> {
    MIGRATIONS
        .iter()
        .map(|(name, sql)| Migration::from_static(name, sql))
        .collect()
}

pub async fn open(path: PathBuf) -> Result<StateDb, sqlitedb::Error> {
    let path = DbPath::try_from(path)?;
    let db = Db::open(path, options()).await?;
    StateDb::tracking(db)
        .upgrade(&migrations(), refuse_unconverted_draws)
        .await
}

fn has_unconverted_draws(connection: &rusqlite::Connection) -> rusqlite::Result<bool> {
    connection.query_row(PREDATES_DRAW_SCOPES_SQL, [], |row| row.get(0))
}

async fn refuse_unconverted_draws(state: &StateDb) -> Result<(), sqlitedb::Error> {
    let unconverted = state
        .read(|connection| Ok::<_, sqlitedb::Error>(has_unconverted_draws(connection)?))
        .await?;
    if unconverted {
        return Err(sqlitedb::Error::Migrations(UNCONVERTED_DRAWS.into()));
    }
    Ok(())
}

pub async fn attach(path: PathBuf) -> Result<StateDb<Attached>, sqlitedb::Error> {
    let path = DbPath::try_from(path)?;
    Ok(StateDb::tracking(
        Db::<Attached>::attach(path, options()).await?,
    ))
}

pub async fn record_fresh_origin<R: Role>(
    db: &StateDb<R>,
) -> Result<(), WriteError<rusqlite::Error>> {
    db.write(WriteOptions::default(), |tx| {
        tx.execute(RECORD_FRESH_ORIGIN_SQL, [tx.now_ms()]).map(drop)
    })
    .await
}

pub async fn read_origin<R: Role>(db: &StateDb<R>) -> Result<Origin, OriginError> {
    db.read(query_origin).await
}

fn query_origin(connection: &rusqlite::Connection) -> Result<Origin, OriginError> {
    connection
        .query_row(READ_ORIGIN_SQL, [], |row| {
            Ok(Origin {
                disposition: row.get(0)?,
                source_target_id: row.get(1)?,
            })
        })
        .optional()
        .map_err(|source| OriginError::Read(source.into()))?
        .ok_or(OriginError::Missing)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub disposition: String,
    pub source_target_id: Option<String>,
}

#[derive(Debug, Error)]
pub enum OriginError {
    #[error("state database has no origin receipt; writer cannot start")]
    Missing,
    #[error("statedb: read origin receipt")]
    Read(#[from] sqlitedb::Error),
}
