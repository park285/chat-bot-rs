use std::time::SystemTime;

use chatbot_features::types::date_only;
use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Params, params};
use tokio::time::Instant;

use super::ledger::{expire_draws, select_due_draws};
use super::queries::{PRUNE_DRAWS, PRUNE_USAGE};
use super::{day::kst_today, error::Error};

pub async fn expire_due_draw_claims(
    db: &StateDb,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let limit = sql_limit(limit);
    db.write(bounded(deadline), move |tx| {
        expire_draws(tx, &select_due_draws(tx, limit)?)
    })
    .await
    .map_err(Error::from_write)
}

pub async fn prune_terminal_draw_operations(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let (before, limit) = (unix_ms(before), sql_limit(limit));
    db.write(bounded(deadline), move |tx| {
        prune(tx, PRUNE_DRAWS, params![before, limit])
    })
    .await
    .map_err(Error::from_write)
}

pub async fn prune_usage_before(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, Error> {
    let (before, limit) = (date_only(kst_today(before)), sql_limit(limit));
    db.write(bounded(deadline), move |tx| {
        prune(tx, PRUNE_USAGE, params![before, limit])
    })
    .await
    .map_err(Error::from_write)
}

fn prune(tx: &Tx<'_>, statement: &str, args: impl Params) -> Result<usize, Error> {
    tx.execute(statement, args).map_err(Error::sql("prune"))
}

fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn bounded(deadline: Option<Instant>) -> WriteOptions {
    WriteOptions {
        deadline,
        ..WriteOptions::default()
    }
}
