use std::time::Duration;

use chatbot_state::storage::statedb::{Tx, duration_ms};
use sqlitedb::rusqlite::params;

use super::{error::ProjectionError, model::SearchSnapshot};

pub(super) const ADVANCE_PROJECTION_HEAD: &str =
    include_str!("../queries/advance_projection_head.sql");

pub const NEGATIVE_QUERY_TTL: Duration = Duration::from_mins(5);

pub const NEGATIVE_QUERY_MAX_CHARS: usize = 100;

pub const NEGATIVE_QUERY_ROOM_CAP: i64 = 256;

const DELETE_NEGATIVE_QUERY: &str = include_str!("../queries/delete_negative_query.sql");
const UPSERT_NEGATIVE_QUERY: &str = include_str!("../queries/upsert_negative_query.sql");
const PURGE_EXPIRED_NEGATIVE_QUERIES: &str =
    include_str!("../queries/purge_expired_negative_queries.sql");
const CAP_NEGATIVE_QUERIES: &str = include_str!("../queries/cap_negative_queries.sql");

pub(super) fn apply(
    tx: &Tx<'_>,
    room_id: &str,
    snapshot: &SearchSnapshot,
) -> Result<(), ProjectionError> {
    tx.execute(
        ADVANCE_PROJECTION_HEAD,
        params![room_id, snapshot.durable_head, tx.now_ms()],
    )
    .map_err(ProjectionError::sql("advance projection head"))?;
    apply_negative_marker(tx, room_id, snapshot)
}

fn apply_negative_marker(
    tx: &Tx<'_>,
    room_id: &str,
    snapshot: &SearchSnapshot,
) -> Result<(), ProjectionError> {
    let query = snapshot.query.trim();
    if query.is_empty() {
        return Ok(());
    }
    if !snapshot.matches.is_empty() {
        tx.execute(DELETE_NEGATIVE_QUERY, params![room_id, query])
            .map_err(ProjectionError::sql("clear negative query marker"))?;
        return Ok(());
    }
    if query.chars().count() > NEGATIVE_QUERY_MAX_CHARS {
        return Ok(());
    }
    let ttl_ms = duration_ms(NEGATIVE_QUERY_TTL);
    tx.execute(
        UPSERT_NEGATIVE_QUERY,
        params![room_id, query, snapshot.durable_head, ttl_ms, tx.now_ms()],
    )
    .map_err(ProjectionError::sql("write negative query marker"))?;
    tx.execute(
        PURGE_EXPIRED_NEGATIVE_QUERIES,
        params![room_id, tx.now_ms()],
    )
    .map_err(ProjectionError::sql("purge expired negative markers"))?;
    tx.execute(
        CAP_NEGATIVE_QUERIES,
        params![room_id, NEGATIVE_QUERY_ROOM_CAP],
    )
    .map_err(ProjectionError::sql("cap negative markers per room"))?;
    Ok(())
}
