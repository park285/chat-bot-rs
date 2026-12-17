use std::collections::BTreeMap;
use std::slice;

use chatbot_state::storage::statedb::Tx;
use chatbot_state::storage::webhook_inbox::DrawEvidence;
use serde_json::Value;
use sqlitedb::rusqlite::{OptionalExtension, params};

use super::queries::{
    EXPIRE_DRAWS, GET_USAGE, READ_INBOX_DRAWS, REFUND_USAGE, RESERVE_USAGE, SELECT_DUE_DRAWS,
};
use super::{DrawState, Error};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Reserved {
    pub allowed: bool,
    pub used: i64,
}

type ExpiredRow = (String, String, bool, DrawState);

pub(super) fn reserve_usage(
    tx: &Tx<'_>,
    user_id: &str,
    date: &str,
    limit: i64,
) -> Result<Reserved, Error> {
    let reserved: Option<i64> = tx
        .query_row(RESERVE_USAGE, params![user_id, date, limit], |row| {
            row.get(0)
        })
        .optional()
        .map_err(Error::sql("reserve draw quota"))?;
    if let Some(used) = reserved {
        return Ok(Reserved {
            allowed: true,
            used,
        });
    }
    let used: Option<i64> = tx
        .query_row(GET_USAGE, params![user_id, date], |row| row.get(0))
        .optional()
        .map_err(Error::sql("read draw quota"))?;
    Ok(Reserved {
        allowed: false,
        used: used.unwrap_or_default(),
    })
}

pub(super) fn refund_usage(
    tx: &Tx<'_>,
    user_id: &str,
    date: &str,
    amount: i64,
) -> Result<(), Error> {
    tx.execute(REFUND_USAGE, params![user_id, date, amount])
        .map(drop)
        .map_err(Error::sql("refund draw quota"))
}

pub(super) fn expire_draws(tx: &Tx<'_>, message_ids: &[String]) -> Result<usize, Error> {
    if message_ids.is_empty() {
        return Ok(0);
    }
    let expired = expired_rows(tx, &json_list(message_ids))?;
    let mut refunds: BTreeMap<(&str, &str), i64> = BTreeMap::new();
    for (user_id, date, charged, state) in &expired {
        if *charged && *state == DrawState::Released {
            *refunds.entry((user_id, date)).or_default() += 1;
        }
    }
    for ((user_id, date), amount) in refunds {
        refund_usage(tx, user_id, date, amount)?;
    }
    Ok(expired.len())
}

pub(super) fn expire_draw(tx: &Tx<'_>, message_id: &String) -> Result<usize, Error> {
    expire_draws(tx, slice::from_ref(message_id))
}

fn expired_rows(tx: &Tx<'_>, ids: &str) -> Result<Vec<ExpiredRow>, Error> {
    let mut statement = tx
        .prepare_cached(EXPIRE_DRAWS)
        .map_err(Error::sql("expire draws"))?;
    statement
        .query_map(params![ids, tx.now_ms()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(Error::sql("expire draws"))?
        .collect::<Result<_, _>>()
        .map_err(Error::sql("read expired draws"))
}

pub(super) fn select_due_draws(tx: &Tx<'_>, limit: i64) -> Result<Vec<String>, Error> {
    let mut statement = tx
        .prepare_cached(SELECT_DUE_DRAWS)
        .map_err(Error::sql("select expired draws"))?;
    statement
        .query_map(params![limit, tx.now_ms()], |row| row.get(0))
        .map_err(Error::sql("select expired draws"))?
        .collect::<Result<_, _>>()
        .map_err(Error::sql("select expired draws"))
}

pub(super) fn read_inbox_draws(tx: &Tx<'_>, message_ids: &[String]) -> Result<DrawEvidence, Error> {
    let mut statement = tx
        .prepare_cached(READ_INBOX_DRAWS)
        .map_err(Error::sql("read inbox draws"))?;
    let rows = statement
        .query_map(params![json_list(message_ids), tx.now_ms()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })
        .map_err(Error::sql("read inbox draws"))?;
    let mut evidence = DrawEvidence::default();
    for row in rows {
        let (message_id, state, blocked) = row.map_err(Error::sql("scan inbox draw"))?;
        if blocked {
            evidence.blocked.push(message_id);
        } else {
            evidence.states.insert(message_id, state);
        }
    }
    Ok(evidence)
}

fn json_list(values: &[String]) -> String {
    Value::from(values).to_string()
}
