use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::unix_ms;
use sqlitedb::rusqlite::{OptionalExtension, params};

use super::super::repository::{expire_claim, replay_cutoff_ms};

use super::super::error::Error;
use super::super::identity::claim_id;
use super::super::policy::Normalized;
use super::super::queries::{
    ACTIVE_CLAIM_WINDOW, CLAIM_ITEMS, COUNT_DUE, IGNORE_EXPIRED, IGNORE_RECENT, INSERT_CLAIM,
    SELECT_DUE,
};
use super::{Capture, Observation};
use chatbot_platform::mention_digest::ClaimResult;

const REPLY_THREAD_SCOPE: i64 = 2;

fn ms_before(time: SystemTime, window: Duration) -> i64 {
    time.checked_sub(window).map_or(i64::MIN, unix_ms)
}

fn sql_count(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

pub(super) struct ReturnWindow {
    expired_before_ms: i64,
    cutoff_ms: i64,
    claim_limit: usize,
}

impl ReturnWindow {
    pub(super) fn new(policy: &Normalized, admitted_at: SystemTime) -> Self {
        Self {
            expired_before_ms: ms_before(admitted_at, policy.retention),
            cutoff_ms: ms_before(admitted_at, policy.recent_window),
            claim_limit: policy.claim_limit,
        }
    }

    pub(super) fn resolve(
        &self,
        capture: &Capture<'_>,
        reply_thread_id: &str,
        observation: &mut Observation,
    ) -> Result<(), Error> {
        let (tx, input) = (capture.tx, capture.input);
        let (room, sender, admitted) = (&input.room_id, &input.sender_user_id, capture.admitted_ms);
        observation.expired += tx
            .execute(
                IGNORE_EXPIRED,
                params![room, sender, self.expired_before_ms, admitted],
            )
            .map_err(Error::sql("expire pending mention inbox items"))?;
        observation.recent += tx
            .execute(
                IGNORE_RECENT,
                params![room, sender, self.cutoff_ms, admitted],
            )
            .map_err(Error::sql("ignore recent mention inbox items"))?;
        let window = tx
            .query_row(
                ACTIVE_CLAIM_WINDOW,
                params![room, sender, replay_cutoff_ms(tx.now())],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()
            .map_err(Error::sql("read active mention digest claim"))?;
        let active = match window {
            None => false,
            Some((_, false)) => true,
            Some((id, true)) => match expire_claim(tx, capture.locks, &id)? {
                None => true,
                Some(count) => {
                    observation.failed += count;
                    false
                }
            },
        };
        let due = if active {
            Vec::new()
        } else {
            self.due_item_ids(capture)?
        };
        observation.claim = Some(if active {
            ClaimResult::ActiveExists
        } else if due.is_empty() {
            ClaimResult::Empty
        } else {
            self.create_claim(capture, reply_thread_id, &due)?
        });
        Ok(())
    }

    fn due_item_ids(&self, capture: &Capture<'_>) -> Result<Vec<i64>, Error> {
        let input = capture.input;
        let mut statement = capture
            .tx
            .prepare_cached(SELECT_DUE)
            .map_err(Error::sql("select due mention inbox items"))?;
        statement
            .query_map(
                params![
                    input.room_id,
                    input.sender_user_id,
                    self.cutoff_ms,
                    sql_count(self.claim_limit)
                ],
                |row| row.get(0),
            )
            .map_err(Error::sql("select due mention inbox items"))?
            .collect::<Result<_, _>>()
            .map_err(Error::sql("read due mention inbox items"))
    }

    fn create_claim(
        &self,
        capture: &Capture<'_>,
        reply_thread_id: &str,
        item_ids: &[i64],
    ) -> Result<ClaimResult, Error> {
        let (tx, input) = (capture.tx, capture.input);
        let due: i64 = tx
            .query_row(
                COUNT_DUE,
                params![input.room_id, input.sender_user_id, self.cutoff_ms],
                |row| row.get(0),
            )
            .map_err(Error::sql("count due mention inbox items"))?;
        let claim = claim_id(
            &input.room_id,
            &input.sender_user_id,
            capture.source_message,
        );
        let remaining = due.saturating_sub(sql_count(item_ids.len())).max(0);
        let inserted = tx
            .execute(
                INSERT_CLAIM,
                params![
                    claim,
                    input.room_id,
                    input.sender_user_id,
                    capture.source_message,
                    reply_thread_id,
                    REPLY_THREAD_SCOPE,
                    capture.admitted_ms,
                    remaining,
                    tx.now_ms(),
                ],
            )
            .map_err(Error::sql("insert mention digest claim"))?;
        if inserted == 0 {
            return Ok(ClaimResult::ActiveExists);
        }
        let ids = serde_json::Value::from(item_ids).to_string();
        let claimed = tx
            .execute(CLAIM_ITEMS, params![claim, ids, capture.admitted_ms])
            .map_err(Error::sql("claim mention inbox items"))?;
        if claimed != item_ids.len() {
            return Err(Error::RowCount {
                action: "claim mention inbox items",
                updated: claimed,
                expected: item_ids.len(),
            });
        }
        Ok(ClaimResult::Created)
    }
}
