use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::iter;

use chatbot_state::storage::statedb::{Tx, duration_ms};
use sqlitedb::rusqlite::{OptionalExtension, params};

use super::{
    NEGATIVE_QUERY_MAX_CHARS, NEGATIVE_QUERY_ROOM_CAP, PROJECTION_TTL, ProjectionError,
    STATUS_FRESH, SearchSnapshot,
};
use crate::profile::history::NicknameMatch;

const READ_PROJECTION_AS_OF: &str = include_str!("../queries/read_projection_as_of.sql");
const CLEAR_PROJECTION_QUERY_SCOPE: &str =
    include_str!("../queries/clear_projection_query_scope.sql");
const CLEAR_PROJECTION_USER_SCOPE: &str =
    include_str!("../queries/clear_projection_user_scope.sql");
const INSERT_PROJECTION_EVENT: &str = include_str!("../queries/insert_projection_event.sql");
const UPSERT_PROJECTION_SYNC_STATE: &str =
    include_str!("../queries/upsert_projection_sync_state.sql");
const DELETE_NEGATIVE_QUERY: &str = include_str!("../queries/delete_negative_query.sql");
const UPSERT_NEGATIVE_QUERY: &str = include_str!("../queries/upsert_negative_query.sql");
const PURGE_EXPIRED_NEGATIVE_QUERIES: &str =
    include_str!("../queries/purge_expired_negative_queries.sql");
const CAP_NEGATIVE_QUERIES: &str = include_str!("../queries/cap_negative_queries.sql");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRow {
    pub user_id: String,
    pub source_log_id: i64,
    pub previous: String,
    pub current: String,
    pub created_at: i64,
}

pub fn source_log_id(room_id: &str, user_id: &str, index: usize, timestamp: i64) -> i64 {
    let seed = i64::try_from(index).unwrap_or(i64::MAX).wrapping_add(1);
    let mixed = room_id
        .chars()
        .chain(iter::once(':'))
        .chain(user_id.chars())
        .fold(seed, |hash, character| {
            hash.wrapping_mul(31)
                .wrapping_add(i64::from(u32::from(character)))
        });
    mixed.wrapping_mul(31).wrapping_add(timestamp) & i64::MAX
}

pub fn event_rows(room_id: &str, matches: &[NicknameMatch]) -> Vec<EventRow> {
    let mut rows: Vec<EventRow> = Vec::new();
    let mut positions: HashMap<(String, i64), usize> = HashMap::new();
    for matched in matches {
        let user_id = matched.user_id.trim();
        if user_id.is_empty() {
            continue;
        }
        for (index, entry) in matched.history.iter().enumerate() {
            let row = EventRow {
                user_id: user_id.to_owned(),
                source_log_id: source_log_id(room_id, user_id, index, entry.timestamp),
                previous: entry.old_nickname.trim().to_owned(),
                current: entry.new_nickname.trim().to_owned(),
                created_at: entry.timestamp,
            };
            match positions.entry((row.user_id.clone(), row.source_log_id)) {
                Entry::Occupied(slot) => rows[*slot.get()] = row,
                Entry::Vacant(slot) => {
                    slot.insert(rows.len());
                    rows.push(row);
                }
            }
        }
    }
    rows
}

fn scope_user_ids(matches: &[NicknameMatch]) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    matches
        .iter()
        .filter(|matched| !matched.user_id.trim().is_empty())
        .flat_map(|matched| [matched.user_id.as_str(), matched.user_id.trim()])
        .filter(|user_id| seen.insert(*user_id))
        .collect()
}

pub(super) fn apply(
    tx: &Tx<'_>,
    room_id: &str,
    snapshot: &SearchSnapshot,
) -> Result<(), ProjectionError> {
    let as_of: Option<i64> = tx
        .query_row(READ_PROJECTION_AS_OF, [room_id], |row| row.get(0))
        .optional()
        .map_err(ProjectionError::sql("read projection sync state"))?;
    if as_of.unwrap_or_default() > snapshot.durable_head {
        return Ok(());
    }
    clear_scope(tx, room_id, snapshot)?;
    for row in event_rows(room_id, &snapshot.matches) {
        tx.execute(
            INSERT_PROJECTION_EVENT,
            params![
                room_id,
                row.source_log_id,
                row.user_id,
                row.previous,
                row.current,
                row.created_at
            ],
        )
        .map_err(ProjectionError::sql("insert projection events"))?;
    }
    tx.execute(
        UPSERT_PROJECTION_SYNC_STATE,
        params![
            room_id,
            snapshot.durable_head,
            duration_ms(PROJECTION_TTL),
            STATUS_FRESH,
            tx.now_ms()
        ],
    )
    .map_err(ProjectionError::sql("upsert projection sync state"))?;
    apply_negative_marker(tx, room_id, snapshot)
}

fn clear_scope(
    tx: &Tx<'_>,
    room_id: &str,
    snapshot: &SearchSnapshot,
) -> Result<(), ProjectionError> {
    let query = snapshot.query.trim();
    if !query.is_empty() {
        tx.execute(CLEAR_PROJECTION_QUERY_SCOPE, params![room_id, query])
            .map_err(ProjectionError::sql("clear projection query scope"))?;
    }
    let user_ids = scope_user_ids(&snapshot.matches);
    if user_ids.is_empty() {
        return Ok(());
    }
    let encoded = serde_json::to_string(&user_ids).map_err(ProjectionError::Encode)?;
    tx.execute(CLEAR_PROJECTION_USER_SCOPE, params![room_id, encoded])
        .map_err(ProjectionError::sql("clear projection user scope"))?;
    Ok(())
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
    let ttl_ms = duration_ms(PROJECTION_TTL);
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
