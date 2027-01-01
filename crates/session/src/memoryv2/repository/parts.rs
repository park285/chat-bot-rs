use chatbot_state::storage::statedb::Tx;
use serde::Serialize;
use sqlitedb::rusqlite::params;

use super::super::codec::encode;
use super::error::ContextError;
use super::queries;

pub(super) fn save_part(
    tx: &Tx<'_>,
    sid: &str,
    part: &str,
    body: &str,
) -> Result<(), ContextError> {
    tx.execute(queries::SAVE_PART, params![sid, part, body])
        .map(drop)
        .map_err(|source| ContextError::sql(&source))
}

pub(super) fn save_json_part<T: Serialize>(
    tx: &Tx<'_>,
    sid: &str,
    part: &str,
    value: &T,
) -> Result<(), ContextError> {
    let body = encode(value).map_err(|_| ContextError::Unsupported)?;
    save_part(tx, sid, part, &body)
}

pub(super) fn refresh_expiry(tx: &Tx<'_>, sid: &str, seconds: i64) -> Result<(), ContextError> {
    tx.execute(queries::REFRESH_EXPIRY, params![sid, seconds, tx.now_ms()])
        .map(drop)
        .map_err(|source| ContextError::sql(&source))
}
