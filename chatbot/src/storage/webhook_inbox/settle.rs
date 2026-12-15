use std::time::SystemTime;

use super::queries::READ_COMMAND_EFFECT;
use sqlitedb::rusqlite::OptionalExtension;
use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::recovery::{Candidates, RecoveryResult};
use super::store::{self, Change, ClaimRef, Step};
use super::{DeadReason, Error, Item, Repository};
use crate::storage::statedb::unix_ms;

const MAX_ERROR_CHARS: usize = 1000;
const EXHAUSTED_REASON: &str = "max attempts exhausted";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement<'a> {
    Succeeded,
    Retry {
        detail: &'a str,
        available_at: SystemTime,
        max_attempts: i64,
        terminal: Option<DeadReason>,
    },
    Unattempted {
        available_at: SystemTime,
    },
    StaleClaim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Succeeded,
    Retry,
    Dead(DeadReason),
    Stale,
    Released,
}

impl Repository {
    pub async fn settle(
        &self,
        item: &Item,
        settlement: Settlement<'_>,
        deadline: Option<Instant>,
    ) -> Result<Transition, Error> {
        let options = WriteOptions {
            priority: Priority::High,
            deadline,
        };
        let claim = ClaimRef::of(item);
        let (change, transition) = match settlement {
            Settlement::Succeeded => (
                change(Step::Complete, Some(String::new()), false),
                Transition::Succeeded,
            ),
            Settlement::Retry {
                detail,
                available_at,
                max_attempts,
                terminal,
            } => retry(
                detail,
                available_at,
                dead_reason(terminal, item.attempts, max_attempts),
            ),
            Settlement::Unattempted { available_at } => (
                change(Step::DeferUntil(unix_ms(available_at)), None, false),
                Transition::Released,
            ),
            Settlement::StaleClaim => {
                let recovered = self.reconcile(Candidates::Claim(claim), options).await?;
                return stale_transition(recovered);
            }
        };
        self.db
            .write(options, move |tx| {
                let (change, transition) = command_decision(tx, claim.id, change, transition)?;
                store::transition(tx, &claim, &change)?;
                Ok(transition)
            })
            .await
            .map_err(Error::from_write)
    }
}

fn command_decision(
    tx: &crate::storage::statedb::Tx<'_>,
    id: i64,
    change: Change,
    transition: Transition,
) -> Result<(Change, Transition), Error> {
    if matches!(transition, Transition::Dead(DeadReason::OutcomeUnknown)) {
        return Ok((change, transition));
    }
    let decision: Option<String> = tx
        .query_row(READ_COMMAND_EFFECT, [id], |row| row.get(0))
        .optional()
        .map_err(Error::sql("read command effect"))?
        .flatten();
    let reason = match (decision.as_deref(), transition) {
        (Some("generating" | "summarizing"), _) => DeadReason::OutcomeUnknown,
        (_, Transition::Dead(DeadReason::Permanent)) => return Ok((change, transition)),
        (Some("permanent"), _) => DeadReason::Permanent,
        (
            Some("finished"),
            Transition::Retry | Transition::Released | Transition::Dead(DeadReason::MaxAttempts),
        ) => {
            return Ok((
                self::change(Step::Complete, Some(String::new()), false),
                Transition::Succeeded,
            ));
        }
        (Some("unknown"), _)
        | (
            Some("staged" | "delivered" | "cursor" | "finalize" | "finalize_permanent"),
            Transition::Succeeded,
        ) => DeadReason::OutcomeUnknown,
        _ => return Ok((change, transition)),
    };
    Ok((dead_change(reason.as_str()), Transition::Dead(reason)))
}

const fn change(step: Step, detail: Option<String>, retry: bool) -> Change {
    Change {
        step,
        detail,
        retry,
    }
}

fn retry(detail: &str, available_at: SystemTime, dead: Option<DeadReason>) -> (Change, Transition) {
    match dead {
        Some(reason) => (dead_change(detail), Transition::Dead(reason)),
        None => (
            change(
                Step::ReleaseAt(unix_ms(available_at)),
                Some(truncate(detail)),
                true,
            ),
            Transition::Retry,
        ),
    }
}

fn dead_reason(
    terminal: Option<DeadReason>,
    attempts: i64,
    max_attempts: i64,
) -> Option<DeadReason> {
    terminal.or_else(|| {
        (max_attempts > 0 && attempts >= max_attempts).then_some(DeadReason::MaxAttempts)
    })
}

pub(super) fn dead_change(detail: &str) -> Change {
    let detail = truncate(detail);
    let reason = if detail.is_empty() {
        EXHAUSTED_REASON.to_owned()
    } else {
        detail.clone()
    };
    change(Step::ManualReview(reason), Some(detail), false)
}

fn truncate(detail: &str) -> String {
    detail.trim().chars().take(MAX_ERROR_CHARS).collect()
}

const fn stale_transition(recovered: RecoveryResult) -> Result<Transition, Error> {
    if recovered.count() == 0 {
        Err(Error::ClaimLost)
    } else if recovered.unknown > 0 {
        Ok(Transition::Dead(DeadReason::OutcomeUnknown))
    } else if recovered.permanent > 0 {
        Ok(Transition::Dead(DeadReason::Permanent))
    } else if recovered.completed > 0 {
        Ok(Transition::Succeeded)
    } else {
        Ok(Transition::Stale)
    }
}
