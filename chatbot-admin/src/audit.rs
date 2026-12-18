mod cursor;
mod error;
mod render;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use serde::{Deserialize, Serialize};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Connection, params};
use time::OffsetDateTime;

pub use cursor::{InvalidCursor, decode_cursor, encode_cursor};
pub use error::Error;
pub use render::render_chat;

pub const LIST_MAX_LIMIT: usize = 200;
pub const LIST_CHUNK_SIZE: usize = 64;

const DEFAULT_LIST_LIMIT: usize = 50;
const APPEND_PRUNE_BATCH: usize = 2 * LIST_CHUNK_SIZE;

const INSERT_SQL: &str = include_str!("audit/queries/insert_admin_audit.sql");
const TRIM_SQL: &str = include_str!("audit/queries/trim_admin_audit.sql");
const LIST_SQL: &str = include_str!("audit/queries/list_admin_audit.sql");
const PRUNE_SQL: &str = include_str!("audit/queries/prune_admin_audit.sql");

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub action: String,
    pub admin_user_id: String,
    pub room_id: String,
    pub thread_id: String,
    pub user_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Entry {
    pub action: String,
    pub admin_user_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub room_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub thread_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user_id: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
    pub limit: usize,
    pub offset: usize,
    pub since: Option<SystemTime>,
    pub cursor: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListPage {
    pub items: Vec<Entry>,
    pub has_more: bool,
    pub total_count: usize,
    pub next_cursor: Option<String>,
}

#[derive(Clone)]
pub struct AuditLog {
    db: Arc<StateDb>,
    max_entries: u64,
    retention: Duration,
}

struct AppendRow {
    created_utc: String,
    payload: Vec<u8>,
    max_entries: u64,
    cutoff: String,
}

impl AuditLog {
    pub const fn new(db: Arc<StateDb>, max_entries: u64, retention: Duration) -> Self {
        Self {
            db,
            max_entries,
            retention,
        }
    }

    pub async fn append(&self, event: Event) -> Result<(), Error> {
        self.append_at(event, SystemTime::now()).await
    }

    async fn append_at(&self, event: Event, now: SystemTime) -> Result<(), Error> {
        let row = self.row(event, now)?;
        self.db
            .write(WriteOptions::default(), move |tx| append(tx, &row))
            .await
            .map_err(Error::from_write)
    }

    fn row(&self, event: Event, now: SystemTime) -> Result<AppendRow, Error> {
        let stamp = utc(now).ok_or(Error::ClockOutOfRange)?;
        let mut entry = Entry {
            action: event.action,
            admin_user_id: event.admin_user_id,
            room_id: event.room_id,
            thread_id: event.thread_id,
            user_id: event.user_id,
            created_at: format!("{}Z", date_time(stamp)),
        };
        for field in [
            &mut entry.action,
            &mut entry.admin_user_id,
            &mut entry.room_id,
            &mut entry.thread_id,
            &mut entry.user_id,
        ] {
            *field = field.trim().to_owned();
        }
        let row = AppendRow {
            created_utc: format!("{}.000000000Z", date_time(stamp)),
            payload: serde_json::to_vec(&entry).map_err(Error::Encode)?,
            max_entries: self.max_entries,
            cutoff: self.cutoff(now, None),
        };
        Ok(row)
    }

    pub fn append_in_transaction(&self, tx: &Tx<'_>, event: Event) -> Result<(), Error> {
        append(tx, &self.row(event, tx.now())?)
    }

    pub async fn list(&self, options: ListOptions) -> Result<ListPage, Error> {
        self.list_at(options, SystemTime::now()).await
    }

    async fn list_at(&self, options: ListOptions, now: SystemTime) -> Result<ListPage, Error> {
        let limit = match options.limit {
            0 => DEFAULT_LIST_LIMIT,
            limit => limit.min(LIST_MAX_LIMIT),
        };
        let offset = match options.cursor.as_deref().map(str::trim) {
            Some(cursor) if !cursor.is_empty() => {
                decode_cursor(cursor).map_err(Error::InvalidCursor)?
            }
            _ => options.offset,
        };
        let cutoff = self.cutoff(now, options.since);
        self.db
            .read(move |connection| read_page(connection, &cutoff, limit, offset))
            .await
    }

    pub fn prune_expired(&self, tx: &Tx<'_>, limit: usize) -> Result<usize, Error> {
        if limit == 0 {
            return Ok(0);
        }
        prune(tx, &self.cutoff(tx.now(), None), limit)
    }

    fn cutoff(&self, now: SystemTime, since: Option<SystemTime>) -> String {
        let retained = if self.retention.is_zero() {
            None
        } else {
            now.checked_sub(self.retention)
        };
        since
            .max(retained)
            .and_then(utc)
            .map_or_else(String::new, |floor| {
                format!("{}.{:09}Z", date_time(floor), floor.nanosecond())
            })
    }
}

fn append(tx: &Tx<'_>, row: &AppendRow) -> Result<(), Error> {
    tx.execute(
        INSERT_SQL,
        params![row.created_utc, row.payload, tx.now_ms()],
    )
    .map_err(Error::sql("insert audit entry"))?;
    if row.max_entries > 0 {
        tx.execute(TRIM_SQL, [sql_count(row.max_entries)])
            .map_err(Error::sql("trim audit entries"))?;
    }
    prune(tx, &row.cutoff, APPEND_PRUNE_BATCH).map(drop)
}

fn prune(tx: &Tx<'_>, cutoff: &str, limit: usize) -> Result<usize, Error> {
    tx.execute(PRUNE_SQL, params![cutoff, sql_count(limit), tx.now_ms()])
        .map_err(Error::sql("prune audit entries"))
}

fn read_page(
    connection: &Connection,
    cutoff: &str,
    limit: usize,
    offset: usize,
) -> Result<ListPage, Error> {
    let mut statement = connection
        .prepare_cached(LIST_SQL)
        .map_err(Error::sql("list audit entries"))?;
    let bounds = params![
        cutoff,
        sql_count(limit),
        sql_count(offset),
        unix_ms(SystemTime::now())
    ];
    let rows = statement
        .query_map(bounds, |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
        })
        .map_err(Error::sql("list audit entries"))?;
    let mut page = ListPage::default();
    for row in rows {
        let (total, payload) = row.map_err(Error::sql("read audit entry"))?;
        page.total_count = usize::try_from(total).unwrap_or_default();
        if let Some(payload) = payload {
            page.items
                .push(serde_json::from_slice(&payload).map_err(Error::InvalidStoredEntry)?);
        }
    }
    let next = offset.saturating_add(page.items.len());
    if next < page.total_count {
        page.has_more = true;
        page.next_cursor = Some(encode_cursor(next));
    }
    Ok(page)
}

fn sql_count(count: impl TryInto<i64>) -> i64 {
    count.try_into().unwrap_or(i64::MAX)
}

fn utc(time: SystemTime) -> Option<OffsetDateTime> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok()?,
        Err(before) => -i128::try_from(before.duration().as_nanos()).ok()?,
    };
    OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
}

fn date_time(time: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute(),
        time.second()
    )
}
