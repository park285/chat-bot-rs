use std::error::Error as StdError;
use std::fmt;

use sqlitedb::rusqlite::{self, params, types::Value};
use sqlitedb::{WriteError, WriteOptions};

use super::queries::{
    BLOCK_DEAD_RESOLUTION_OUTBOX, CHECK_DEAD_RESOLUTION, READ_DEAD_RESOLUTION_INBOX,
    READ_DEAD_RESOLUTION_METADATA, READ_DEAD_RESOLUTION_OUTBOX, RESOLVE_DEAD_METADATA,
};
use super::store::{json_list, row_count};
use crate::storage::statedb::{StateDb, Tx};

const MAX_IDS: usize = 8;
const MAX_OPERATOR_CHARS: usize = 128;
const OPERATOR_SPACE: [char; 6] = [' ', '\t', '\n', '\r', '\u{c}', '\u{b}'];
const DISPOSITION: &str = "closed_without_replay";
const STAGED: &str = "staged";
const BLOCKED: &str = "blocked";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeadResolution {
    pub target_rows: usize,
    pub newly_resolved_rows: usize,
    pub newly_blocked_rows: usize,
    pub rows_without_outbox: usize,
}

#[derive(Debug)]
pub enum ResolveDeadError {
    InvalidIds,
    DuplicateIds,
    InvalidOperator,
    MissingInbox,
    MissingMetadata,
    UnsafeRows,
    MissingOutbox,
    CountMismatch(&'static str),
    Postcondition,
    MissingColumn(&'static str),
    Sql(&'static str, rusqlite::Error),
    Unavailable(sqlitedb::Error),
    CommitUnknown(rusqlite::Error),
}

impl ResolveDeadError {
    fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => {
                Self::Unavailable(source)
            }
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Unavailable(sqlitedb::Error::Deadline),
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }

    fn detail(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIds => write!(
                formatter,
                "dead resolution requires 1..{MAX_IDS} positive IDs"
            ),
            Self::DuplicateIds => formatter.write_str("dead resolution IDs must be unique"),
            Self::InvalidOperator => write!(
                formatter,
                "dead resolution operator must contain 1..{MAX_OPERATOR_CHARS} trimmed characters"
            ),
            Self::MissingInbox => {
                formatter.write_str("dead resolution requires every inbox row to exist")
            }
            Self::MissingMetadata => {
                formatter.write_str("dead resolution requires every inbox metadata row to exist")
            }
            Self::UnsafeRows => formatter.write_str(
                "dead resolution preconditions failed: require dead inbox, any reply outbox to be text-only staged/blocked and matching or absent resolution",
            ),
            Self::MissingOutbox => formatter.write_str(
                "dead resolution requires a reply outbox for every inbox row unless --allow-missing-outbox is given",
            ),
            Self::CountMismatch(table) => {
                write!(formatter, "dead resolution {table} update count mismatch")
            }
            Self::Postcondition => formatter.write_str("dead resolution postconditions failed"),
            Self::MissingColumn(name) => write!(formatter, "dead resolution column {name:?} missing"),
            Self::Sql(action, _) => formatter.write_str(action),
            Self::Unavailable(source) => fmt::Display::fmt(source, formatter),
            Self::CommitUnknown(_) => formatter.write_str("commit outcome unknown"),
        }
    }

    const fn is_input(&self) -> bool {
        matches!(
            self,
            Self::InvalidIds | Self::DuplicateIds | Self::InvalidOperator
        )
    }
}

impl fmt::Display for ResolveDeadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.is_input() {
            formatter.write_str("resolve webhook inbox dead rows: ")?;
        }
        self.detail(formatter)
    }
}

impl StdError for ResolveDeadError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Sql(_, source) | Self::CommitUnknown(source) => Some(source),
            Self::Unavailable(source) => source.source(),
            _ => None,
        }
    }
}

struct Batch {
    ids: String,
    count: usize,
    operator: String,
    allow_missing_outbox: bool,
}

struct Update {
    table: &'static str,
    action: &'static str,
}

const OUTBOX_UPDATE: Update = Update {
    table: "outbox",
    action: "update dead resolution outbox rows",
};
const INBOX_UPDATE: Update = Update {
    table: "inbox",
    action: "update dead resolution inbox rows",
};

#[derive(Clone, Debug, PartialEq)]
struct Table {
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    inbox: Table,
    metadata: Table,
    outbox: Table,
}

pub async fn resolve_dead<R: sqlitedb::Role>(
    db: &StateDb<R>,
    ids: &[i64],
    operator: &str,
    allow_missing_outbox: bool,
) -> Result<DeadResolution, ResolveDeadError> {
    let operator = operator.trim_matches(OPERATOR_SPACE).to_owned();
    validate(ids, &operator)?;
    let batch = Batch {
        ids: json_list(ids),
        count: ids.len(),
        operator,
        allow_missing_outbox,
    };
    db.write(WriteOptions::default(), move |tx| resolve(tx, &batch))
        .await
        .map_err(ResolveDeadError::from_write)
}

fn validate(ids: &[i64], operator: &str) -> Result<(), ResolveDeadError> {
    if ids.is_empty() || ids.len() > MAX_IDS || ids.iter().any(|id| *id <= 0) {
        return Err(ResolveDeadError::InvalidIds);
    }
    let mut unique = ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != ids.len() {
        return Err(ResolveDeadError::DuplicateIds);
    }
    let chars = operator.chars().count();
    if chars == 0 || chars > MAX_OPERATOR_CHARS {
        return Err(ResolveDeadError::InvalidOperator);
    }
    Ok(())
}

fn resolve(tx: &Tx<'_>, batch: &Batch) -> Result<DeadResolution, ResolveDeadError> {
    let rows_without_outbox = check(tx, batch)?;
    let now = tx.now_ms();
    let (expected, newly) = Snapshot::read(tx, &batch.ids)?.resolved(now, &batch.operator)?;
    expect_changed(
        tx.execute(BLOCK_DEAD_RESOLUTION_OUTBOX, params![batch.ids, now]),
        &OUTBOX_UPDATE,
        newly.newly_blocked_rows,
    )?;
    expect_changed(
        tx.execute(
            RESOLVE_DEAD_METADATA,
            params![batch.ids, now, batch.operator],
        ),
        &INBOX_UPDATE,
        newly.newly_resolved_rows,
    )?;
    if Snapshot::read(tx, &batch.ids)? != expected {
        return Err(ResolveDeadError::Postcondition);
    }
    Ok(DeadResolution {
        target_rows: batch.count,
        rows_without_outbox,
        ..newly
    })
}

fn check(tx: &Tx<'_>, batch: &Batch) -> Result<usize, ResolveDeadError> {
    let (inbox, metadata, unsafe_rows, without_outbox): (i64, i64, bool, i64) = tx
        .query_row(
            CHECK_DEAD_RESOLUTION,
            params![batch.ids, batch.operator],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|source| ResolveDeadError::Sql("check dead resolution rows", source))?;
    if usize::try_from(inbox).ok() != Some(batch.count) {
        return Err(ResolveDeadError::MissingInbox);
    }
    if usize::try_from(metadata).ok() != Some(batch.count) {
        return Err(ResolveDeadError::MissingMetadata);
    }
    if unsafe_rows {
        return Err(ResolveDeadError::UnsafeRows);
    }
    if without_outbox > 0 && !batch.allow_missing_outbox {
        return Err(ResolveDeadError::MissingOutbox);
    }
    Ok(row_count(without_outbox))
}

fn expect_changed(
    changed: rusqlite::Result<usize>,
    update: &Update,
    want: usize,
) -> Result<(), ResolveDeadError> {
    let changed = changed.map_err(|source| ResolveDeadError::Sql(update.action, source))?;
    if changed == want {
        Ok(())
    } else {
        Err(ResolveDeadError::CountMismatch(update.table))
    }
}

impl Snapshot {
    fn read(tx: &Tx<'_>, ids: &str) -> Result<Self, ResolveDeadError> {
        Ok(Self {
            inbox: Table::read(tx, READ_DEAD_RESOLUTION_INBOX, ids)?,
            metadata: Table::read(tx, READ_DEAD_RESOLUTION_METADATA, ids)?,
            outbox: Table::read(tx, READ_DEAD_RESOLUTION_OUTBOX, ids)?,
        })
    }

    fn resolved(
        mut self,
        now: i64,
        operator: &str,
    ) -> Result<(Self, DeadResolution), ResolveDeadError> {
        let resolution =
            self.metadata
                .indexes(["resolved_at", "resolved_by", "resolution_disposition"])?;
        let outbox = self.outbox.indexes(["state", "terminal_at"])?;
        let newly = DeadResolution {
            newly_resolved_rows: resolve_rows(&mut self.metadata.rows, resolution, now, operator),
            newly_blocked_rows: block_rows(&mut self.outbox.rows, outbox, now),
            ..DeadResolution::default()
        };
        Ok((self, newly))
    }
}

fn resolve_rows(rows: &mut [Vec<Value>], columns: [usize; 3], now: i64, operator: &str) -> usize {
    let [resolved_at, resolved_by, disposition] = columns;
    let mut resolved = 0;
    for row in rows
        .iter_mut()
        .filter(|row| row[resolved_at] == Value::Null)
    {
        row[resolved_at] = Value::Integer(now);
        row[resolved_by] = Value::Text(operator.to_owned());
        row[disposition] = Value::Text(DISPOSITION.to_owned());
        resolved += 1;
    }
    resolved
}

fn block_rows(rows: &mut [Vec<Value>], columns: [usize; 2], now: i64) -> usize {
    let [state, terminal_at] = columns;
    let staged = Value::Text(STAGED.to_owned());
    let mut blocked = 0;
    for row in rows.iter_mut().filter(|row| row[state] == staged) {
        row[state] = Value::Text(BLOCKED.to_owned());
        if row[terminal_at] == Value::Null {
            row[terminal_at] = Value::Integer(now);
        }
        blocked += 1;
    }
    blocked
}

impl Table {
    fn read(tx: &Tx<'_>, sql: &str, ids: &str) -> Result<Self, ResolveDeadError> {
        let failed = |source| ResolveDeadError::Sql("read dead resolution rows", source);
        let mut statement = tx.prepare(sql).map_err(failed)?;
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let width = columns.len();
        let rows = statement
            .query_map([ids], |row| {
                (0..width).map(|index| row.get(index)).collect()
            })
            .map_err(failed)?
            .collect::<Result<Vec<Vec<Value>>, _>>()
            .map_err(|source| ResolveDeadError::Sql("scan dead resolution row", source))?;
        Ok(Self { columns, rows })
    }

    fn indexes<const N: usize>(
        &self,
        names: [&'static str; N],
    ) -> Result<[usize; N], ResolveDeadError> {
        let mut found = [0; N];
        for (slot, name) in found.iter_mut().zip(names) {
            *slot = self
                .columns
                .iter()
                .position(|column| column == name)
                .ok_or(ResolveDeadError::MissingColumn(name))?;
        }
        Ok(found)
    }
}
