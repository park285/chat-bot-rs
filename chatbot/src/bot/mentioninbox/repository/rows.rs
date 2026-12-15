use sqlitedb::rusqlite::types::{FromSql, FromSqlError, FromSqlResult, Type, ValueRef};
use sqlitedb::rusqlite::{self, Row};

use super::super::{Claim, Item};
use crate::mention_digest::{
    ClaimResult, ClaimState, ItemState, PolicyPhase, PolicyScope, RecordResult, Resolution,
    SendResult, UnknownLabel,
};
use crate::storage::statedb::from_unix_ms;

macro_rules! read_labels {
    ($($name:ident),+) => {
        $(
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value
                    .as_str()?
                    .parse()
                    .map_err(|error: UnknownLabel| FromSqlError::Other(Box::new(error)))
            }
        }
        )+
    };
}

read_labels!(
    ItemState,
    ClaimState,
    Resolution,
    RecordResult,
    ClaimResult,
    SendResult,
    PolicyPhase,
    PolicyScope
);

fn time_at(row: &Row<'_>, index: usize) -> rusqlite::Result<std::time::SystemTime> {
    row.get(index).map(from_unix_ms)
}

fn optional_time_at(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<std::time::SystemTime>> {
    row.get::<_, Option<i64>>(index)
        .map(|value| value.map(from_unix_ms))
}

pub(super) fn claim_row(row: &Row<'_>) -> rusqlite::Result<Claim> {
    Ok(Claim {
        id: row.get(0)?,
        room_id: row.get(1)?,
        target_user_id: row.get(2)?,
        return_message_id: row.get(3)?,
        reply_thread_id: row.get(4)?,
        reply_thread_scope: row.get(5)?,
        returned_at: time_at(row, 6)?,
        state: row.get(7)?,
        markdown_body: row.get(8)?,
        body_sha256: row.get(9)?,
        remaining_count: row.get(10)?,
        attempts: row.get(11)?,
        first_attempt_at: optional_time_at(row, 12)?,
        last_attempt_at: optional_time_at(row, 13)?,
        completed_at: optional_time_at(row, 14)?,
        created_at: time_at(row, 15)?,
        updated_at: time_at(row, 16)?,
        rich_text: row.get(17)?,
    })
}

pub(super) fn item_row(row: &Row<'_>) -> rusqlite::Result<Item> {
    let resolution: Option<String> = row.get(11)?;
    Ok(Item {
        id: row.get(0)?,
        room_id: row.get(1)?,
        target_user_id: row.get(2)?,
        source_message_id: row.get(3)?,
        source_thread_scope: row.get(4)?,
        source_thread_id: row.get(5)?,
        sender_user_id: row.get(6)?,
        sender_name_snapshot: row.get(7)?,
        mentioned_at: time_at(row, 8)?,
        state: row.get(9)?,
        claim_id: row.get(10)?,
        resolution: resolution
            .filter(|reason| !reason.is_empty())
            .map(|reason| {
                reason.parse::<Resolution>().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(11, Type::Text, Box::new(error))
                })
            })
            .transpose()?,
        consumed_at: optional_time_at(row, 12)?,
        created_at: time_at(row, 13)?,
        updated_at: time_at(row, 14)?,
    })
}
