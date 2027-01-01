use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use chatbot_platform::digest::sha256_hex;
use iris_client::webhook::{BoxError, SetOnceNonceStore};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::queries::{INSERT_NONCE, PRUNE_NONCE};
use super::store::sql_count;
use super::{admission::SCOPE, error::Error};
use crate::storage::statedb::{StateDb, Tx, duration_ms};

const MAX_BATCH: usize = 32;

type Answer = Result<bool, Arc<Error>>;

struct Check {
    digest: String,
    ttl_ms: i64,
    result: oneshot::Sender<Answer>,
    duplicate: bool,
}

struct Subscription {
    cutoff: Instant,
    _interest: Arc<DropGuard>,
}

struct Batch {
    interest: Weak<DropGuard>,
    checks: Vec<Check>,
    deadline: Instant,
    sealed: bool,
}

impl Batch {
    fn record(&mut self, tx: &Tx<'_>) -> Result<(), Error> {
        self.sealed = true;
        for check in &mut self.checks {
            if check.result.is_closed() {
                continue;
            }
            let changed = tx
                .execute(
                    INSERT_NONCE,
                    params![SCOPE, check.digest, check.ttl_ms, tx.now_ms()],
                )
                .map_err(Error::sql("record nonce"))?;
            check.duplicate = changed == 0;
        }
        Ok(())
    }

    async fn commit(db: Arc<StateDb>, batch: Arc<Mutex<Self>>, deadline: Instant) {
        let writing = Arc::clone(&batch);
        let options = WriteOptions {
            deadline: Some(deadline),
            ..WriteOptions::default()
        };
        let outcome = db
            .write(options, move |tx| {
                writing
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .record(tx)
            })
            .await
            .map_err(|error| Arc::new(Error::from_write(error)));
        let checks = {
            let mut batch = batch.lock().unwrap_or_else(PoisonError::into_inner);
            batch.sealed = true;
            std::mem::take(&mut batch.checks)
        };
        for check in checks {
            let _ = check.result.send(outcome.clone().map(|()| check.duplicate));
        }
    }
}

pub struct ReplayStore {
    db: Arc<StateDb>,
    timeout: Duration,
    pending: Mutex<Weak<Mutex<Batch>>>,
}

impl ReplayStore {
    pub const fn new(db: Arc<StateDb>, timeout: Duration) -> Self {
        Self {
            db,
            timeout,
            pending: Mutex::new(Weak::new()),
        }
    }

    fn submit(&self, check: Check, deadline: Instant, join: bool) -> Result<Subscription, Error> {
        let token = self.db.operation()?;
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if join
            && let Some(batch) = pending.upgrade()
            && let Ok(mut open) = batch.try_lock()
            && !open.sealed
            && open.checks.len() < MAX_BATCH
            && open.deadline > Instant::now()
            && open.deadline <= deadline
            && let Some(interest) = open.interest.upgrade()
        {
            open.checks.push(check);
            return Ok(Subscription {
                cutoff: open.deadline,
                _interest: interest,
            });
        }
        let canceled = CancellationToken::new();
        let interest = Arc::new(canceled.clone().drop_guard());
        let batch = Arc::new(Mutex::new(Batch {
            interest: Arc::downgrade(&interest),
            checks: vec![check],
            deadline,
            sealed: false,
        }));
        *pending = Arc::downgrade(&batch);
        let db = Arc::clone(&self.db);
        tokio::spawn(async move {
            tokio::select! {
                biased;
                ()=canceled.cancelled()=>{}
                ()=Batch::commit(db,batch,deadline)=>{}
            }
            drop(token);
        });
        Ok(Subscription {
            cutoff: deadline,
            _interest: interest,
        })
    }
}

impl SetOnceNonceStore for ReplayStore {
    async fn is_duplicate(&self, key: &str, ttl: Duration) -> Result<bool, BoxError> {
        if key.is_empty() {
            return Err(Error::Invalid("empty webhook replay key").into());
        }
        if ttl.is_zero() {
            return Err(Error::Invalid("webhook replay ttl must be positive").into());
        }
        let deadline = Instant::now() + self.timeout;
        let digest = sha256_hex(key.as_bytes());
        let ttl_ms = duration_ms(ttl).max(1);
        let mut join = true;
        loop {
            let (result, reply) = oneshot::channel();
            let check = Check {
                digest: digest.clone(),
                ttl_ms,
                result,
                duplicate: false,
            };
            let subscription = self.submit(check, deadline, join)?;
            match reply.await? {
                Ok(duplicate) => return Ok(duplicate),
                Err(error)
                    if subscription.cutoff < deadline
                        && error.is_interrupted()
                        && Instant::now() < deadline =>
                {
                    join = false;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

pub fn prune_nonce(tx: &Tx<'_>, limit: usize) -> Result<usize, Error> {
    tx.execute(PRUNE_NONCE, params![SCOPE, sql_count(limit), tx.now_ms()])
        .map_err(Error::sql("prune nonce"))
}

#[cfg(test)]
mod tests;
