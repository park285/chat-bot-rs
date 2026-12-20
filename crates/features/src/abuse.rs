mod error;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_provider::config::GuardEscalation;
use chatbot_state::storage::statedb::{StateDb, Tx, duration_ms, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;

pub use error::Error;

const RECORD_VIOLATION_SQL: &str = include_str!("abuse/queries/record_violation.sql");
const RECORD_MESSAGE_COUNT_SQL: &str = include_str!("abuse/queries/record_message_count.sql");
const RECORD_MUTE_SQL: &str = include_str!("abuse/queries/record_mute.sql");
const CLEAR_VIOLATIONS_SQL: &str = include_str!("abuse/queries/clear_violations.sql");
const MUTED_SQL: &str = include_str!("abuse/queries/muted.sql");
const PRUNE_SQL: &str = include_str!("abuse/queries/prune_abuse_state.sql");

const STAGE_TTL_FLOOR: Duration = Duration::from_hours(1);
const STAGE_TTL_MUTES: u32 = 4;
const STORAGE_PRECISION: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Counted,
    Muted(Duration),
}

#[derive(Clone)]
pub struct StateTracker {
    db: Arc<StateDb>,
    policy: GuardEscalation,
}

impl StateTracker {
    pub const fn new(db: Arc<StateDb>, policy: GuardEscalation) -> Self {
        Self { db, policy }
    }

    pub async fn record(&self, key: &str) -> Result<Outcome, Error> {
        let key = key.to_owned();
        let policy = self.policy;
        self.db
            .write(WriteOptions::default(), move |tx| record(tx, &key, &policy))
            .await
            .map_err(Error::from_write)
    }

    pub async fn muted(&self, key: &str) -> Result<bool, Error> {
        let key = key.to_owned();
        self.db
            .read(move |connection| {
                connection
                    .query_row(MUTED_SQL, params![key, unix_ms(SystemTime::now())], |row| {
                        row.get(0)
                    })
                    .map_err(Error::sql("read mute"))
            })
            .await
    }
}

pub fn prune_expired(tx: &Tx<'_>, limit: usize) -> Result<usize, Error> {
    if limit == 0 {
        return Ok(0);
    }
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    tx.execute(PRUNE_SQL, params![limit, tx.now_ms()])
        .map_err(Error::sql("prune abuse state"))
}

fn record(tx: &Tx<'_>, key: &str, policy: &GuardEscalation) -> Result<Outcome, Error> {
    let now = tx.now_ms();
    let violations: i64 = tx
        .query_row(
            RECORD_VIOLATION_SQL,
            params![key, duration_ms(policy.window), now],
            |row| row.get(0),
        )
        .map_err(Error::sql("record violation"))?;
    if i128::from(violations) < i128::from(policy.threshold) {
        return Ok(Outcome::Counted);
    }
    let stage_ttl = STAGE_TTL_FLOOR.max(policy.max_mute.saturating_mul(STAGE_TTL_MUTES));
    let stage: i64 = tx
        .query_row(
            RECORD_MESSAGE_COUNT_SQL,
            params![key, duration_ms(stage_ttl), now],
            |row| row.get(0),
        )
        .map_err(Error::sql("record escalation stage"))?;
    let mute = next_mute(policy.base_mute, policy.max_mute, stage);
    if mute < STORAGE_PRECISION {
        return Err(Error::MuteBelowPrecision);
    }
    tx.execute(RECORD_MUTE_SQL, params![key, duration_ms(mute), now])
        .map_err(Error::sql("record mute"))?;
    tx.execute(CLEAR_VIOLATIONS_SQL, [key])
        .map_err(Error::sql("clear violations"))?;
    Ok(Outcome::Muted(mute))
}

fn next_mute(base: Duration, max: Duration, stage: i64) -> Duration {
    if base > max {
        return max;
    }
    let mut mute = base;
    for _ in 1..stage {
        let doubled = mute.saturating_mul(2);
        if doubled >= max {
            return max;
        }
        mute = doubled;
    }
    mute
}
