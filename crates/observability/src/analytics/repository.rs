use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::{self, Connection, params};
use sqlitedb::{WriteError, WriteOptions};
use thiserror::Error;
use tokio::time::Instant;
use uuid::Uuid;

use super::aggregate::{AggregateError, Aggregation, Row};
use super::observation::Observation;
use super::pricing::{OPENAI_PRICES, TokenPrice};
use super::snapshot::{Aggregate, Snapshot, Window};
use chatbot_platform::sqlite::{StateDb, Tx, duration_ms, unix_ms};

const RECORD_SQL: &str = include_str!("queries/record.sql");
const READ_SQL: &str = include_str!("queries/read.sql");
const AVAILABLE_SINCE_SQL: &str = include_str!("queries/available_since.sql");
const PRUNE_SQL: &str = include_str!("queries/prune.sql");

pub const PRUNE_INTERVAL: Duration = Duration::from_mins(5);
const RETENTION: Duration = Duration::from_hours(30 * 24);
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_GROUPS: usize = 64;
const MAX_POINTS: usize = 289;
const URN_PREFIX: &str = "urn:uuid:";
const HYPHENATED_ID_LEN: usize = 36;

pub struct Repository {
    db: Arc<StateDb>,
    recording_errors: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MillisRange {
    pub from: i64,
    pub to: i64,
    pub stride: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Reading {
    pub available_since: Option<i64>,
    pub aggregate: Aggregate,
}

impl Repository {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self {
            db,
            recording_errors: AtomicU64::new(0),
        }
    }

    pub fn recording_errors(&self) -> u64 {
        self.recording_errors.load(Ordering::Relaxed)
    }

    pub fn count_recording_error(&self) {
        self.recording_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn persist(
        &self,
        observation: Observation,
        deadline: Instant,
    ) -> Result<(), RecordError> {
        let outcome = self.insert(observation, deadline).await;
        if let Err(error) = &outcome {
            self.count_recording_error();
            if matches!(error, RecordError::Write(_)) {
                tracing::warn!("admin_analytics_record_failed");
            }
        }
        outcome
    }

    pub async fn persist_batch(&self, observations: Vec<Observation>, deadline: Instant) {
        let rows: Vec<InsertRow> = observations
            .into_iter()
            .filter_map(|observation| {
                InsertRow::new(observation)
                    .inspect_err(|_| self.count_recording_error())
                    .ok()
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let options = WriteOptions {
            deadline: Some(deadline),
            ..WriteOptions::default()
        };
        let written = self
            .db
            .write(options, move |tx| {
                rows.iter().try_for_each(|row| row.insert(tx))
            })
            .await;
        if written.is_err() {
            self.recording_errors
                .fetch_add(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
            tracing::warn!(rows = count, "admin_analytics_record_failed");
        }
    }

    async fn insert(&self, observation: Observation, deadline: Instant) -> Result<(), RecordError> {
        let row = InsertRow::new(observation)?;
        let options = WriteOptions {
            deadline: Some(deadline),
            ..WriteOptions::default()
        };
        self.db
            .write(options, move |tx| row.insert(tx))
            .await
            .map_err(RecordError::Write)
    }

    pub async fn read(&self, window: Window) -> Result<Snapshot, ReadError> {
        self.read_at(window, SystemTime::now()).await
    }

    pub async fn read_at(&self, window: Window, now: SystemTime) -> Result<Snapshot, ReadError> {
        let to_ms = unix_ms(now);
        let range = MillisRange {
            from: to_ms - window.span_ms(),
            to: to_ms,
            stride: window.bucket_ms(),
        };
        let reading = self.read_range(range, OPENAI_PRICES).await?;
        let aggregate = reading.aggregate;
        if aggregate.groups.len() > MAX_GROUPS
            || aggregate.series.len() > MAX_POINTS
            || aggregate.request_series.len() > MAX_POINTS
        {
            return Err(ReadError::DisplayLimits);
        }
        Ok(Snapshot {
            status: "ok",
            window,
            from: range.from,
            to: to_ms,
            bucket_seconds: window.bucket_ms() / 1000,
            generated_at: to_ms,
            available_since: reading.available_since,
            coverage: "recorded_calls",
            recording_errors: self.recording_errors(),
            aggregate,
        })
    }

    pub(super) async fn read_range(
        &self,
        range: MillisRange,
        prices: &'static [TokenPrice],
    ) -> Result<Reading, ReadError> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let scan_deadline = deadline.into_std();
        let read = self
            .db
            .read(move |connection| scan(connection, range, prices, scan_deadline));
        tokio::time::timeout_at(deadline, read)
            .await
            .map_err(|_| ReadError::Expired)?
    }

    pub async fn prune(&self) -> Result<(), WriteError<rusqlite::Error>> {
        self.db
            .write(WriteOptions::default(), |tx| {
                let cutoff = tx.now_ms() - duration_ms(RETENTION);
                tx.execute(PRUNE_SQL, [cutoff]).map(drop)
            })
            .await
    }
}

fn scan(
    connection: &Connection,
    range: MillisRange,
    prices: &[TokenPrice],
    deadline: std::time::Instant,
) -> Result<Reading, ReadError> {
    let tx = connection
        .unchecked_transaction()
        .map_err(ReadError::sql("begin"))?;
    let available_since = tx
        .query_row(AVAILABLE_SINCE_SQL, [], |row| row.get(0))
        .map_err(ReadError::sql("available since"))?;
    let mut aggregation = Aggregation::new(prices, range.stride);
    {
        let mut statement = tx
            .prepare(READ_SQL)
            .map_err(ReadError::sql("query observations"))?;
        let mut rows = statement
            .query(params![range.from, range.to])
            .map_err(ReadError::sql("query observations"))?;
        while let Some(row) = rows
            .next()
            .map_err(ReadError::sql("iterate observations"))?
        {
            if std::time::Instant::now() >= deadline {
                return Err(ReadError::Expired);
            }
            aggregation.add(&scan_row(row).map_err(ReadError::sql("scan observation"))?);
        }
    }
    tx.rollback().map_err(ReadError::sql("finish"))?;
    Ok(Reading {
        available_since,
        aggregate: aggregation.finish().map_err(ReadError::Aggregate)?,
    })
}

fn scan_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        provider: row.get(0)?,
        model: row.get(1)?,
        operation: row.get(2)?,
        started_at: row.get(3)?,
        duration_ms: bounded(row, 4)?,
        outcome: row.get(5)?,
        reported: row.get(6)?,
        input: counter(row, 7)?,
        output: counter(row, 8)?,
        cached_input: counter(row, 9)?,
        cache_write: counter(row, 10)?,
        reasoning: counter(row, 11)?,
        cost: row
            .get::<_, Option<i64>>(12)?
            .map(|cost| u64::try_from(cost).map_err(|_| out_of_range(12, cost)))
            .transpose()?,
        complete: row.get(13)?,
        price_version: row.get(14)?,
        search: counter(row, 15)?,
    })
}

fn counter(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<i64> {
    let value: i64 = row.get(index)?;
    if value < 0 {
        return Err(out_of_range(index, value));
    }
    Ok(value)
}

fn bounded(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u32> {
    let value: i64 = row.get(index)?;
    u32::try_from(value).map_err(|_| out_of_range(index, value))
}

const fn out_of_range(index: usize, value: i64) -> rusqlite::Error {
    rusqlite::Error::IntegralValueOutOfRange(index, value)
}

struct InsertRow {
    observation: Observation,
    cost: Option<i64>,
    complete: bool,
    version: String,
    billing: String,
}

impl InsertRow {
    fn new(observation: Observation) -> Result<Self, RecordError> {
        if !is_observation_id(&observation.id) || !observation.is_valid() {
            return Err(RecordError::Invalid);
        }
        let estimate = observation.estimate();
        let billing = serde_json::to_string(&observation.billing).map_err(RecordError::Billing)?;
        Ok(Self {
            observation,
            cost: estimate.nanodollars,
            complete: estimate.complete,
            version: estimate.version,
            billing,
        })
    }

    fn insert(&self, tx: &Tx<'_>) -> rusqlite::Result<()> {
        let observation = &self.observation;
        let usage = observation.usage;
        tx.execute(
            RECORD_SQL,
            params![
                observation.id,
                observation.provider.as_str(),
                observation.model,
                observation.operation,
                unix_ms(observation.started_at),
                duration_ms(observation.duration),
                observation.outcome.map(super::observation::Outcome::as_str),
                usage.reported,
                usage.input,
                usage.output,
                usage.cached_input,
                usage.cache_write,
                usage.reasoning_output,
                self.cost,
                self.complete,
                self.version,
                observation.search_requests,
                self.billing,
            ],
        )
        .map(drop)
    }
}

fn is_observation_id(id: &str) -> bool {
    let urn = id.len() == URN_PREFIX.len() + HYPHENATED_ID_LEN;
    Uuid::parse_str(id).is_ok() && (!urn || id.starts_with(URN_PREFIX))
}

#[derive(Debug, Error)]
pub enum RecordError {
    #[error("analytics observation is invalid")]
    Invalid,
    #[error("encode analytics billing")]
    Billing(#[source] serde_json::Error),
    #[error("insert observation")]
    Write(#[source] WriteError<rusqlite::Error>),
}

#[derive(Debug, Error)]
pub enum ReadError {
    #[error("read admin analytics")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("read admin analytics: {0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("read admin analytics: deadline expired")]
    Expired,
    #[error("aggregate admin analytics")]
    Aggregate(#[source] AggregateError),
    #[error("analytics exceeds display limits")]
    DisplayLimits,
}

impl ReadError {
    fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }
}
