use std::time::SystemTime;

use chatbot_state::storage::statedb::{StateDb, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;
use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use super::error::Error;
use super::queries::{PRUNE_LEDGER, PRUNE_REPLIES, PRUNE_SESSION_DELETIONS};
use crate::kst_today;
use chatbot_features::types::date_only;

pub async fn prune_replies_before(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let boundary = Value::Integer(unix_ms(before));
    prune(db, Domain::Replies, boundary, (limit, deadline)).await
}

pub async fn prune_session_deletions_before(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let boundary = Value::Integer(unix_ms(before));
    prune(db, Domain::SessionDeletions, boundary, (limit, deadline)).await
}

pub async fn prune_ledger_before(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let boundary = Value::Text(date_only(kst_today(before)));
    prune(db, Domain::Ledger, boundary, (limit, deadline)).await
}

#[derive(Clone, Copy)]
enum Domain {
    Replies,
    SessionDeletions,
    Ledger,
}

impl Domain {
    const fn statement(self) -> (&'static str, &'static str) {
        match self {
            Self::Replies => (PRUNE_REPLIES, "prune staged question replies"),
            Self::SessionDeletions => {
                (PRUNE_SESSION_DELETIONS, "prune session deletion tombstones")
            }
            Self::Ledger => (PRUNE_LEDGER, "prune AI usage"),
        }
    }
}

async fn prune(
    db: &StateDb,
    domain: Domain,
    boundary: Value,
    (limit, deadline): (usize, Option<Instant>),
) -> Result<usize, Error> {
    let (statement, context) = domain.statement();
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    db.write(
        WriteOptions {
            deadline,
            ..WriteOptions::default()
        },
        move |tx| {
            tx.execute(statement, params![boundary, limit])
                .map_err(Error::sql(context))
        },
    )
    .await
    .map_err(Error::from_write)
}
