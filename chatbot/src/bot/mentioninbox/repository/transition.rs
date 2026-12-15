use std::time::SystemTime;

use iris_client::REPLY_AUTOMATIC_REPLAY_HORIZON;
use sqlitedb::rusqlite::{OptionalExtension, params};

use super::super::delivery::ClaimLocks;
use super::super::error::{Error, Permanent};
use super::super::queries::{
    COMPLETE_CLAIM, COMPLETE_ITEMS, FAIL_CLAIM, FAIL_ITEMS, READ_CLAIM_ITEMS, READ_CLAIM_STATE,
    RECORD_SEND_FAILURE,
};
use super::super::{ClaimState, ItemState, MAX_DELIVERY_ATTEMPTS, Resolution, SendFailure};
use super::{StateRepository, claim_key};
use crate::storage::statedb::{Tx, unix_ms};

pub(in crate::bot::mentioninbox) fn replay_cutoff_ms(now: SystemTime) -> i64 {
    now.checked_sub(REPLY_AUTOMATIC_REPLAY_HORIZON)
        .map_or(i64::MIN, unix_ms)
}

pub(in crate::bot::mentioninbox) fn expire_claim(
    tx: &Tx<'_>,
    locks: &ClaimLocks,
    claim_id: &str,
) -> Result<Option<usize>, Error> {
    let Some(_guard) = locks.try_lock(claim_id) else {
        return Ok(None);
    };
    Transition {
        tx,
        claim_id,
        at_ms: tx.now_ms(),
    }
    .fail()
    .map(Some)
}

struct Transition<'a> {
    tx: &'a Tx<'a>,
    claim_id: &'a str,
    at_ms: i64,
}

impl Transition<'_> {
    fn state(&self) -> Result<ClaimState, Error> {
        self.tx
            .query_row(READ_CLAIM_STATE, [self.claim_id], |row| row.get(0))
            .optional()
            .map_err(Error::sql("read mention digest claim state"))?
            .ok_or(Error::ClaimNotFound)
    }

    fn claimed_items(&self) -> Result<usize, Error> {
        let mut statement = self
            .tx
            .prepare_cached(READ_CLAIM_ITEMS)
            .map_err(Error::sql("read claimed mention items"))?;
        let rows = statement
            .query_map([self.claim_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, ItemState>(1)?))
            })
            .map_err(Error::sql("read claimed mention items"))?;
        let mut count = 0;
        for row in rows {
            let (id, state) = row.map_err(Error::sql("scan claimed mention item"))?;
            if id <= 0 || state != ItemState::Claimed {
                return Err(Error::Permanent(Permanent::ClaimedItemChanged));
            }
            count += 1;
        }
        Ok(count)
    }

    fn execute(&self, statement: &str, action: &'static str) -> Result<usize, Error> {
        self.tx
            .execute(statement, params![self.claim_id, self.at_ms])
            .map_err(Error::sql(action))
    }
}

fn complete(transition: &Transition<'_>) -> Result<usize, Error> {
    transition.complete()
}

fn fail(transition: &Transition<'_>) -> Result<usize, Error> {
    transition.fail()
}

fn send_failure(transition: &Transition<'_>) -> Result<Option<ResolvedFailure>, Error> {
    transition.send_failure()
}

struct ResolvedFailure {
    failure: SendFailure,
    resolved: usize,
}

impl Transition<'_> {
    fn complete(&self) -> Result<usize, Error> {
        match self.state()? {
            ClaimState::Delivered => return Ok(0),
            ClaimState::Ready => {}
            ClaimState::Preparing | ClaimState::Failed => return Err(Error::ClaimNotReady),
        }
        let expected = self.claimed_items()?;
        if expected == 0 {
            return Err(Error::Permanent(Permanent::NoClaimedItems));
        }
        let updated = self.execute(COMPLETE_ITEMS, "complete mention digest claim items")?;
        if updated != expected {
            return Err(Error::Permanent(Permanent::CompletionCount {
                updated,
                expected,
            }));
        }
        if self.execute(COMPLETE_CLAIM, "complete mention digest claim")? != 1 {
            return Err(Error::Permanent(Permanent::ClaimStateChanged));
        }
        Ok(expected)
    }

    fn fail(&self) -> Result<usize, Error> {
        match self.state()? {
            ClaimState::Delivered | ClaimState::Failed => return Ok(0),
            ClaimState::Preparing | ClaimState::Ready => {}
        }
        let expected = self.claimed_items()?;
        self.fail_items(expected)?;
        let failed = self.execute(FAIL_CLAIM, "mark mention digest claim failed")?;
        if failed != 1 {
            return Err(Error::RowCount {
                action: "mark mention digest claim failed",
                updated: failed,
                expected: 1,
            });
        }
        Ok(expected)
    }

    fn fail_items(&self, expected: usize) -> Result<(), Error> {
        let updated = self.execute(FAIL_ITEMS, "resolve mention digest claim items")?;
        if updated == expected {
            Ok(())
        } else {
            Err(Error::RowCount {
                action: "resolve mention digest claim items",
                updated,
                expected,
            })
        }
    }

    fn send_failure(&self) -> Result<Option<ResolvedFailure>, Error> {
        let recorded = self
            .tx
            .query_row(
                RECORD_SEND_FAILURE,
                params![self.claim_id, self.at_ms, MAX_DELIVERY_ATTEMPTS],
                |row| {
                    Ok(SendFailure {
                        attempts: row.get(0)?,
                        state: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(Error::sql("record mention digest send failure"))?;
        let Some(failure) = recorded else {
            return Ok(None);
        };
        if failure.state != ClaimState::Failed {
            return Ok(Some(ResolvedFailure {
                failure,
                resolved: 0,
            }));
        }
        let resolved = self.claimed_items()?;
        self.fail_items(resolved)?;
        Ok(Some(ResolvedFailure { failure, resolved }))
    }
}

impl StateRepository {
    async fn transition<T, F>(&self, claim_id: &str, at: SystemTime, apply: F) -> Result<T, Error>
    where
        F: FnOnce(&Transition<'_>) -> Result<T, Error> + Send + 'static,
        T: Send + 'static,
    {
        let claim_id = claim_key(claim_id)?;
        let at_ms = unix_ms(at);
        self.write(move |tx| {
            apply(&Transition {
                tx,
                claim_id: &claim_id,
                at_ms,
            })
        })
        .await
    }

    pub async fn complete_claim(
        &self,
        claim_id: &str,
        completed_at: SystemTime,
    ) -> Result<(), Error> {
        let completed = self.transition(claim_id, completed_at, complete).await?;
        if completed > 0 {
            self.metrics
                .observe_mention_inbox_resolve(Resolution::Delivered, completed);
        }
        Ok(())
    }

    pub async fn fail_claim(&self, claim_id: &str, failed_at: SystemTime) -> Result<(), Error> {
        let failed = self.transition(claim_id, failed_at, fail).await?;
        if failed > 0 {
            self.metrics
                .observe_mention_inbox_resolve(Resolution::PermanentFailure, failed);
        }
        Ok(())
    }

    pub async fn record_send_failure(
        &self,
        claim_id: &str,
        failed_at: SystemTime,
    ) -> Result<Option<SendFailure>, Error> {
        let recorded = self.transition(claim_id, failed_at, send_failure).await?;
        Ok(recorded.map(|ResolvedFailure { failure, resolved }| {
            if resolved > 0 {
                self.metrics
                    .observe_mention_inbox_resolve(Resolution::PermanentFailure, resolved);
            }
            failure
        }))
    }
}
