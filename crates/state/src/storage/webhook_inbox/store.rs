use std::collections::BinaryHeap;
use std::time::SystemTime;

use iris_client::webhook::{Message, decode_message};
use serde_json::Value;
use sqlitedb::rusqlite::types::ValueRef;
use sqlitedb::rusqlite::{Connection, OptionalExtension, params};
use tokio_util::bytes::Bytes;

use super::admission::{AdmissionWrite, AfterCommit, ClaimResult, Item, SCOPE};
use super::error::Error;
use super::queries::{
    ADMIT_INBOX, CLAIM_CANDIDATES, CLAIM_INBOX, COMPLETE_INBOX, COUNT_CLAIM_METADATA,
    DEFER_INBOX_UNTIL, INSERT_METADATA, MANUAL_REVIEW_INBOX, PARTITION_HEADS,
    PRUNE_INBOX_COMPLETED, PRUNE_INBOX_MANUAL_REVIEW, RELEASE_CLAIM_TOKEN, RELEASE_INBOX_AT,
    UPDATE_RETRY_ERRORS,
};
use crate::storage::statedb::{Tx, from_unix_ms, unix_ms};

const DECODE_FAILURE_DETAIL: &str = "webhook inbox payload decode failed";
const NO_KEPT_CLAIMS: &str = "[]";

type Head = (i64, i64);

pub(super) struct AdmissionRow {
    pub(super) message_id: String,
    pub(super) ordering_key: String,
    pub(super) payload: Bytes,
}

pub(super) enum AdmitAbort {
    Duplicate,
    Failed(Error),
}

pub(super) fn admit(
    tx: &Tx<'_>,
    row: &AdmissionRow,
    record: Option<AdmissionWrite>,
) -> Result<Option<AfterCommit>, AdmitAbort> {
    let failed = |action| move |source| AdmitAbort::Failed(Error::Sql(action, source));
    let now = tx.now_ms();
    tx.query_row(
        ADMIT_INBOX,
        params![
            SCOPE,
            row.message_id,
            row.ordering_key,
            ValueRef::Text(&row.payload),
            now
        ],
        |inserted| inserted.get::<_, i64>(0),
    )
    .optional()
    .map_err(failed("insert inbox row"))?
    .ok_or(AdmitAbort::Duplicate)?;
    let admitted_ms: i64 = tx
        .query_row(
            INSERT_METADATA,
            params![SCOPE, row.message_id],
            |admitted| admitted.get(0),
        )
        .map_err(failed("insert inbox metadata"))?;
    record
        .map(|record| record(tx, from_unix_ms(admitted_ms)))
        .transpose()
        .map_err(|source| AdmitAbort::Failed(Error::Recorder(source)))
}

pub(super) struct ClaimBatch {
    pub(super) token: String,
    pub(super) lease_ms: i64,
    pub(super) limit: usize,
}

struct Lease<'a> {
    token: &'a str,
    until: i64,
    now: i64,
}

struct Claimed {
    id: i64,
    message_id: String,
    payload: String,
    claim_token: String,
    attempts: i64,
    created_at: i64,
    eligible_at: i64,
}

impl Claimed {
    fn claim(&self) -> ClaimRef {
        ClaimRef {
            id: self.id,
            message_id: self.message_id.clone(),
            token: self.claim_token.clone(),
        }
    }

    fn into_item(self, message: Message) -> Item {
        Item {
            id: self.id,
            message_id: self.message_id,
            message,
            attempts: self.attempts,
            created_at: from_unix_ms(self.created_at),
            eligible_at: from_unix_ms(self.eligible_at),
            claim_token: self.claim_token,
        }
    }
}

pub(super) enum Availability {
    Ready,
    Idle(Option<SystemTime>),
}

pub(super) fn availability(db: &Connection) -> Result<Availability, Error> {
    let now = unix_ms(SystemTime::now());
    if heads(db, now, 1)
        .map_err(Error::sql("probe inbox heads"))?
        .is_empty()
    {
        return next_available(db, now).map(Availability::Idle);
    }
    Ok(Availability::Ready)
}

fn next_available(db: &Connection, now: i64) -> Result<Option<SystemTime>, Error> {
    db.prepare_cached(include_str!("queries/next_available.sql"))
        .and_then(|mut statement| {
            statement.query_row(params![SCOPE, now], |row| row.get::<_, i64>(0))
        })
        .optional()
        .map_err(Error::sql("read next scheduled inbox retry"))
        .map(|at| at.map(from_unix_ms))
}

pub(super) fn claim(tx: &Tx<'_>, batch: &ClaimBatch) -> Result<ClaimResult, Error> {
    let now = tx.now_ms();
    let lease = Lease {
        token: &batch.token,
        until: now.saturating_add(batch.lease_ms),
        now,
    };
    let claimed = heads(tx, now, batch.limit)
        .map_err(Error::sql("select inbox heads"))?
        .into_iter()
        .map(|head| claim_head(tx, &lease, head))
        .collect::<Result<Vec<_>, _>>()?;
    require_metadata(tx, &claimed.iter().map(|row| row.id).collect::<Vec<_>>())?;
    let mut result = ClaimResult::default();
    if claimed.len() < batch.limit {
        result.next_available_at = next_available(tx, now)?;
    }
    for row in claimed {
        if let Ok(message) = decode_message(row.payload.as_bytes()) {
            result.items.push(row.into_item(message));
        } else {
            transition(tx, &row.claim(), &dead_change(DECODE_FAILURE_DETAIL))?;
            result.decode_failed_row_ids.push(row.id);
        }
    }
    Ok(result)
}

pub(super) fn heads(
    db: &Connection,
    now: i64,
    limit: usize,
) -> sqlitedb::rusqlite::Result<Vec<Head>> {
    let mut due = db.prepare_cached(CLAIM_CANDIDATES)?;
    let mut keys = db.prepare_cached(PARTITION_HEADS)?;
    let mut candidates = due.query(params![SCOPE, now])?;
    let mut partitions = keys.query(params![SCOPE, now])?;
    let mut ready = Vec::new();
    let mut earliest = BinaryHeap::<(i64, i64, i64)>::new();
    while ready.len() < limit
        && let Some(candidate) = candidates.next()?
    {
        if candidate.get::<_, bool>(2)? {
            ready.push((candidate.get(0)?, candidate.get(1)?));
            continue;
        }
        let Some(head) = partitions.next()? else {
            return Ok(earliest
                .into_sorted_vec()
                .into_iter()
                .map(|(at, _, id)| (id, at))
                .collect());
        };
        if head.get::<_, bool>(3)? {
            earliest.push((head.get(0)?, head.get(1)?, head.get(2)?));
            if earliest.len() > limit {
                earliest.pop();
            }
        }
    }
    Ok(ready)
}

fn claim_head(tx: &Tx<'_>, lease: &Lease<'_>, (id, eligible_at): Head) -> Result<Claimed, Error> {
    tx.query_row(
        CLAIM_INBOX,
        params![SCOPE, id, lease.token, lease.until, lease.now],
        |row| {
            Ok(Claimed {
                id: row.get(0)?,
                message_id: row.get(1)?,
                payload: row.get(3)?,
                claim_token: row.get(4)?,
                attempts: row.get(5)?,
                created_at: row.get(6)?,
                eligible_at,
            })
        },
    )
    .map_err(Error::sql("claim inbox row"))
}

fn require_metadata(tx: &Tx<'_>, ids: &[i64]) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let found: i64 = tx
        .query_row(COUNT_CLAIM_METADATA, [json_list(ids)], |row| row.get(0))
        .map_err(Error::sql("read inbox claim metadata"))?;
    if row_count(found) == ids.len() {
        Ok(())
    } else {
        Err(Error::MissingMetadata("claim"))
    }
}

const MAX_ERROR_CHARS: usize = 1000;
const EXHAUSTED_REASON: &str = "max attempts exhausted";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ClaimRef {
    pub(super) id: i64,
    pub(super) message_id: String,
    pub(super) token: String,
}

impl ClaimRef {
    pub(super) fn of(item: &Item) -> Self {
        Self {
            id: item.id,
            message_id: item.message_id.clone(),
            token: item.claim_token.clone(),
        }
    }
}

pub(super) enum Step {
    Complete,
    ReleaseAt(i64),
    DeferUntil(i64),
    ManualReview(String),
}

pub(super) struct Change {
    pub(super) step: Step,
    pub(super) detail: Option<String>,
    pub(super) retry: bool,
}

pub(super) fn dead_change(detail: &str) -> Change {
    let detail = truncate(detail);
    let reason = if detail.is_empty() {
        EXHAUSTED_REASON.to_owned()
    } else {
        detail.clone()
    };
    Change {
        step: Step::ManualReview(reason),
        detail: Some(detail),
        retry: false,
    }
}

pub(super) fn truncate(detail: &str) -> String {
    detail.trim().chars().take(MAX_ERROR_CHARS).collect()
}

pub(super) fn transition(tx: &Tx<'_>, claim: &ClaimRef, change: &Change) -> Result<(), Error> {
    let now = tx.now_ms();
    let (id, token, message_id) = (claim.id, &claim.token, &claim.message_id);
    let affected = match &change.step {
        Step::Complete => tx.execute(
            COMPLETE_INBOX,
            params![SCOPE, id, token, "", message_id, now],
        ),
        Step::ReleaseAt(at) => tx.execute(
            RELEASE_INBOX_AT,
            params![SCOPE, id, token, at, now, message_id],
        ),
        Step::DeferUntil(at) => tx.execute(
            DEFER_INBOX_UNTIL,
            params![SCOPE, id, token, message_id, at, now],
        ),
        Step::ManualReview(reason) => tx.execute(
            MANUAL_REVIEW_INBOX,
            params![SCOPE, id, token, reason, message_id, now],
        ),
    }
    .map_err(Error::sql("settle inbox claim"))?;
    fenced(affected)?;
    update_metadata(tx, &[id], change.detail.as_deref(), change.retry)
}

pub(super) const fn fenced(affected: usize) -> Result<(), Error> {
    if affected == 0 {
        Err(Error::ClaimLost)
    } else {
        Ok(())
    }
}

pub(super) fn update_metadata(
    tx: &Tx<'_>,
    ids: &[i64],
    detail: Option<&str>,
    retry: bool,
) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let updated = tx
        .execute(UPDATE_RETRY_ERRORS, params![json_list(ids), detail, retry])
        .map_err(Error::sql("update inbox metadata"))?;
    if updated == ids.len() {
        Ok(())
    } else {
        Err(Error::MissingMetadata("transition"))
    }
}

pub(super) fn sql_count(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

pub(super) fn row_count(count: i64) -> usize {
    usize::try_from(count).unwrap_or_default()
}

pub(super) fn json_list(ids: &[i64]) -> String {
    Value::from(ids).to_string()
}

pub(super) fn release_claim_token(tx: &Tx<'_>, token: &str) -> Result<usize, Error> {
    tx.execute(
        RELEASE_CLAIM_TOKEN,
        params![SCOPE, token, NO_KEPT_CLAIMS, tx.now_ms()],
    )
    .map_err(Error::sql("release claim token"))
}

pub(super) fn prune_terminal(
    tx: &Tx<'_>,
    retention_ms: i64,
    before_ms: i64,
    limit: usize,
) -> Result<usize, Error> {
    let now = tx.now_ms();
    let completed = tx
        .execute(
            PRUNE_INBOX_COMPLETED,
            params![SCOPE, retention_ms, sql_count(limit), before_ms, now],
        )
        .map_err(Error::sql("prune inbox completed"))?;
    let remaining = limit.saturating_sub(completed);
    if remaining == 0 {
        return Ok(completed);
    }
    let reviewed = tx
        .execute(
            PRUNE_INBOX_MANUAL_REVIEW,
            params![SCOPE, retention_ms, sql_count(remaining), before_ms, now],
        )
        .map_err(Error::sql("prune inbox manual review"))?;
    Ok(completed + reviewed)
}
