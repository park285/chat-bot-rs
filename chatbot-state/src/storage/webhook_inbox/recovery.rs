use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use serde_json::Value;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Params, params};
use tokio::time::Instant;

use super::queries::{
    APPLY_INBOX_RECOVERY, CLASSIFY_INBOX, SELECT_EXPIRED_INBOX, SELECT_STALE_CLAIM,
    SELECT_STALE_INBOX,
};
use super::store::{ClaimRef, fenced, json_list, sql_count, update_metadata};
use super::{BoxError, Error, OUTCOME_UNKNOWN, PERMANENT_FAILURE, Repository, SCOPE};
use crate::storage::delivery::{CLEAR_REPLY, apply_summary};
use crate::storage::statedb::{Tx, unix_ms};

const STALE_REASON: &str = "inbox age exceeded";

type Candidate = (i64, String, i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Position {
    after_ms: i64,
    after_id: i64,
    before_ms: i64,
}

type RecoveryPage = (RecoveryResult, Option<Position>);
const FIRST: Position = Position {
    after_ms: i64::MIN,
    after_id: 0,
    before_ms: i64::MAX,
};

#[derive(Default)]
pub(super) struct Positions {
    expired: Mutex<Option<Position>>,
    stale: Mutex<Option<Position>>,
}

impl Positions {
    const fn for_scan(&self, candidates: &Candidates) -> Option<&Mutex<Option<Position>>> {
        match candidates {
            Candidates::Expired { .. } => Some(&self.expired),
            Candidates::StaleBefore { .. } => Some(&self.stale),
            Candidates::Claim(_) => None,
        }
    }
}

const METADATA_GROUPS: [(&str, bool); 6] = [
    ("processing lease expired", true),
    ("processing lease expired; max attempts exhausted", false),
    (OUTCOME_UNKNOWN, false),
    ("", false),
    (STALE_REASON, false),
    (PERMANENT_FAILURE, false),
];

pub trait RecoveryReconciler: Send + Sync {
    fn reconcile_inbox_draws(
        &self,
        tx: &Tx<'_>,
        message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawEvidence {
    pub states: BTreeMap<String, String>,
    pub blocked: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpiredClaims {
    pub now: SystemTime,
    pub max_attempts: i64,
    pub limit: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecoveryResult {
    pub blocked: usize,
    pub retried: usize,
    pub dead: usize,
    pub unknown: usize,
    pub permanent: usize,
    pub completed: usize,
    pub stale: usize,
}

impl RecoveryResult {
    pub const fn count(&self) -> usize {
        self.retried + self.dead + self.completed + self.stale
    }
}

pub(super) enum Candidates {
    Expired {
        now_ms: i64,
        max_attempts: i64,
        limit: usize,
    },
    StaleBefore {
        before_ms: i64,
        limit: usize,
    },
    Claim(ClaimRef),
}

impl Candidates {
    fn window(&self, tx: &Tx<'_>, start: Position) -> Position {
        let cutoff = match self {
            Self::Expired { now_ms, .. } => (*now_ms).min(tx.now_ms()),
            Self::StaleBefore { before_ms, .. } => *before_ms,
            Self::Claim(_) => i64::MAX,
        };
        Position {
            before_ms: start.before_ms.min(cutoff),
            ..start
        }
    }

    fn select(&self, tx: &Tx<'_>, page: Position) -> Result<Vec<Candidate>, Error> {
        match self {
            Self::Expired { limit, .. } | Self::StaleBefore { limit, .. } => {
                let sql = if self.stale() {
                    SELECT_STALE_INBOX
                } else {
                    SELECT_EXPIRED_INBOX
                };
                rows(
                    tx,
                    sql,
                    params![
                        SCOPE,
                        page.before_ms,
                        sql_count(*limit),
                        page.after_ms,
                        page.after_id
                    ],
                )
            }
            Self::Claim(claim) => rows(
                tx,
                SELECT_STALE_CLAIM,
                params![SCOPE, claim.id, claim.message_id, claim.token, tx.now_ms()],
            ),
        }
    }

    const fn stale(&self) -> bool {
        !matches!(self, Self::Expired { .. })
    }

    const fn max_attempts(&self) -> i64 {
        match self {
            Self::Expired { max_attempts, .. } => *max_attempts,
            Self::StaleBefore { .. } | Self::Claim(_) => 0,
        }
    }
}

impl Repository {
    pub async fn recover_expired_claims(
        &self,
        expired: ExpiredClaims,
        deadline: Option<Instant>,
    ) -> Result<RecoveryResult, Error> {
        if expired.limit == 0 {
            return Ok(RecoveryResult::default());
        }
        let candidates = Candidates::Expired {
            now_ms: unix_ms(expired.now),
            max_attempts: expired.max_attempts,
            limit: expired.limit,
        };
        self.reconcile(candidates, maintenance(deadline)).await
    }

    pub async fn mark_stale_before(
        &self,
        before: SystemTime,
        limit: usize,
        deadline: Option<Instant>,
    ) -> Result<RecoveryResult, Error> {
        if limit == 0 {
            return Ok(RecoveryResult::default());
        }
        let candidates = Candidates::StaleBefore {
            before_ms: unix_ms(before),
            limit,
        };
        self.reconcile(candidates, maintenance(deadline)).await
    }

    pub(super) async fn reconcile(
        &self,
        candidates: Candidates,
        options: WriteOptions,
    ) -> Result<RecoveryResult, Error> {
        let reconciler = Arc::clone(&self.reconciler);
        let cursor = self.recovery_positions.for_scan(&candidates);
        let start = cursor
            .and_then(|cursor| *cursor.lock().unwrap_or_else(PoisonError::into_inner))
            .unwrap_or(FIRST);
        let (result, next) = self
            .db
            .write(options, move |tx| {
                reconcile(tx, reconciler.as_ref(), &candidates, start)
            })
            .await
            .map_err(Error::from_write)?;
        if let Some(cursor) = cursor {
            *cursor.lock().unwrap_or_else(PoisonError::into_inner) = next;
        }
        Ok(result)
    }
}

pub(super) const fn maintenance(deadline: Option<Instant>) -> WriteOptions {
    WriteOptions {
        priority: sqlitedb::Priority::Normal,
        deadline,
    }
}

fn reconcile(
    tx: &Tx<'_>,
    reconciler: &dyn RecoveryReconciler,
    candidates: &Candidates,
    start: Position,
) -> Result<RecoveryPage, Error> {
    let page = candidates.window(tx, start);
    let rows = candidates.select(tx, page)?;
    let Some((last_id, _, last_time)) = rows.last() else {
        return Ok((RecoveryResult::default(), None));
    };
    let last = Position {
        after_ms: *last_time,
        after_id: *last_id,
        ..page
    };
    let (ids, message_ids): (Vec<i64>, Vec<String>) = rows
        .into_iter()
        .map(|(id, message, _)| (id, message))
        .unzip();
    let evidence = reconciler
        .reconcile_inbox_draws(tx, &message_ids)
        .map_err(Error::Reconcile)?;
    let decisions = classify(tx, &ids, candidates, &evidence)?;
    apply(tx, &decisions)?;
    let full = match candidates {
        Candidates::Expired { limit, .. } | Candidates::StaleBefore { limit, .. } => {
            ids.len() == *limit
        }
        Candidates::Claim(_) => false,
    };
    let next = (full && (decisions.len() < ids.len() || start != FIRST)).then_some(last);
    let result = RecoveryResult {
        blocked: ids.len() - decisions.len(),
        ..record(tx, &decisions)?
    };
    Ok((result, next))
}

fn rows(tx: &Tx<'_>, statement: &str, args: impl Params) -> Result<Vec<Candidate>, Error> {
    let mut statement = tx
        .prepare_cached(statement)
        .map_err(Error::sql("select inbox reconciliation candidates"))?;
    statement
        .query_map(args, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(Error::sql("select inbox reconciliation candidates"))?
        .collect::<Result<_, _>>()
        .map_err(Error::sql("read inbox reconciliation candidates"))
}

struct Decision {
    id: i64,
    message_id: String,
    claim_token: String,
    attempts: i64,
    lease_until: Option<i64>,
    status: String,
    reason: String,
    action: Option<String>,
}

impl Decision {
    fn finalize_delivery(&self, tx: &Tx<'_>) -> Result<(), Error> {
        match (self.action.as_deref(), self.reason.as_str()) {
            (Some("finalize"), "") | (Some("finalize_permanent"), PERMANENT_FAILURE) => {
                let changed = tx
                    .execute(CLEAR_REPLY, params![self.message_id, tx.now_ms()])
                    .map_err(Error::sql("finalize confirmed inbox reply"))?;
                fenced(changed)
            }
            (Some("cursor"), "") => apply_summary(tx, &self.message_id)
                .map_err(Error::sql("apply confirmed summary position")),
            _ => Ok(()),
        }
    }

    fn problem(&self) -> Option<&'static str> {
        if self.id <= 0 || self.message_id.is_empty() || self.attempts < 0 {
            return Some("requires positive ID, messageID and nonnegative attempts");
        }
        if !self.claim_token.is_empty() && self.lease_until.is_none() {
            return Some("requires a processing lease snapshot");
        }
        match (self.status.as_str(), self.reason.is_empty()) {
            ("pending", false) => Some("pending reason must be empty"),
            ("manual_review", true) => Some("manual review requires a reason"),
            ("pending" | "completed" | "manual_review", _) => None,
            _ => Some("has an invalid target status"),
        }
    }

    fn group(&self) -> usize {
        match (self.status.as_str(), self.reason.as_str()) {
            ("pending", _) => 0,
            (_, OUTCOME_UNKNOWN) => 2,
            (_, PERMANENT_FAILURE) => 5,
            ("manual_review", _) => 1,
            (_, STALE_REASON) => 4,
            _ => 3,
        }
    }
}

fn classify(
    tx: &Tx<'_>,
    ids: &[i64],
    candidates: &Candidates,
    evidence: &DrawEvidence,
) -> Result<Vec<Decision>, Error> {
    let states = Value::Object(
        evidence
            .states
            .iter()
            .map(|(message_id, state)| (message_id.clone(), Value::from(state.as_str())))
            .collect(),
    );
    let blocked = Value::from(evidence.blocked.as_slice());
    let args = params![
        SCOPE,
        json_list(ids),
        candidates.stale(),
        candidates.max_attempts(),
        states.to_string(),
        blocked.to_string()
    ];
    let mut statement = tx
        .prepare_cached(CLASSIFY_INBOX)
        .map_err(Error::sql("classify inbox"))?;
    statement
        .query_map(args, |row| {
            Ok(Decision {
                id: row.get(0)?,
                message_id: row.get(1)?,
                claim_token: row.get(2)?,
                attempts: row.get(3)?,
                lease_until: row.get(4)?,
                status: row.get(5)?,
                reason: row.get(6)?,
                action: row.get(7)?,
            })
        })
        .map_err(Error::sql("classify inbox"))?
        .collect::<Result<_, _>>()
        .map_err(Error::sql("read inbox recovery decisions"))
}

fn apply(tx: &Tx<'_>, decisions: &[Decision]) -> Result<(), Error> {
    if let Some((index, problem)) = decisions
        .iter()
        .enumerate()
        .find_map(|(index, decision)| decision.problem().map(|problem| (index, problem)))
    {
        return Err(Error::InvalidDecision(index, problem));
    }
    let now = tx.now_ms();
    decisions.iter().try_for_each(|decision| {
        decision.finalize_delivery(tx)?;
        let affected = tx
            .execute(
                APPLY_INBOX_RECOVERY,
                params![
                    SCOPE,
                    decision.id,
                    decision.message_id,
                    decision.claim_token,
                    decision.attempts,
                    decision.status,
                    decision.reason,
                    true,
                    now,
                    decision.lease_until
                ],
            )
            .map_err(Error::sql("apply inbox recovery"))?;
        fenced(affected)
    })
}

fn record(tx: &Tx<'_>, decisions: &[Decision]) -> Result<RecoveryResult, Error> {
    let mut groups: [Vec<i64>; 6] = Default::default();
    for decision in decisions {
        groups[decision.group()].push(decision.id);
    }
    for ((detail, retry), ids) in METADATA_GROUPS.iter().zip(&groups) {
        update_metadata(tx, ids, Some(detail), *retry)?;
    }
    Ok(RecoveryResult {
        retried: groups[0].len(),
        dead: groups[1].len() + groups[2].len() + groups[5].len(),
        unknown: groups[2].len(),
        permanent: groups[5].len(),
        completed: groups[3].len(),
        stale: groups[4].len(),
        ..RecoveryResult::default()
    })
}
