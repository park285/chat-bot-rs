use std::time::{Duration, SystemTime};

use chatbot_features::usage::{
    begin_session_deletion, complete_session_deletion, session_reply_allowed,
};
use chatbot_state::session::memoryv2::memtypes::Timestamp;
use chatbot_state::session::{
    PrunableSession, PruneRule, PruneScan, PruneSet, SessionId, SessionMetadata, SessionOwner,
    allocate_seq, count_owned_sessions, delete_owned_session, evictable_owner_sessions,
    insert_metadata, prunable_sessions,
};
use chatbot_state::storage::statedb::{Tx, unix_ms};
use sqlitedb::rusqlite::Connection;

use super::Error;

pub(super) struct NewSession {
    pub room_id: String,
    pub user_id: String,
    pub thread_id: String,
    pub session_id: String,
    pub max_count: usize,
}

impl NewSession {
    pub(super) fn owner(&self) -> SessionOwner<'_> {
        SessionOwner::new(&self.room_id, &self.user_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Created {
    pub seq: i64,
    pub pruned: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrunePolicy {
    pub max_count: usize,
    pub stale_ttl: Duration,
}

fn delete_session(tx: &Tx<'_>, owner: SessionOwner<'_>, session_id: &str) -> Result<(), Error> {
    begin_session_deletion(tx, session_id)?;
    delete_owned_session(tx, owner, session_id)?;
    complete_session_deletion(tx, session_id)?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Capacity<'a> {
    pub slots: usize,
    pub protected: &'a [&'a str],
}

pub(super) fn evictions(
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
    max_count: usize,
    capacity: Capacity<'_>,
) -> Result<Vec<String>, Error> {
    if max_count == 0 || capacity.slots == 0 {
        return Ok(Vec::new());
    }
    if capacity.slots > max_count {
        return Err(Error::MaxCount(max_count));
    }
    let count = count_owned_sessions(tx, owner, tx.now_ms())?;
    let excess = count.saturating_sub(max_count - capacity.slots);
    if excess == 0 {
        return Ok(Vec::new());
    }
    let limit = excess.saturating_add(capacity.protected.len());
    let mut candidates = evictable_owner_sessions(tx, owner, tx.now_ms(), limit)?;
    candidates.retain(|id| !capacity.protected.contains(&id.as_str()));
    candidates.truncate(excess);
    if candidates.len() < excess {
        return Err(Error::MaxCount(max_count));
    }
    Ok(candidates)
}

pub(super) fn create(tx: &Tx<'_>, new: &NewSession, protected: &[&str]) -> Result<Created, Error> {
    let seq = allocate_seq(tx, new.owner())?;
    let candidates = evictions(
        tx,
        new.owner(),
        new.max_count,
        Capacity {
            slots: 1,
            protected,
        },
    )?;
    let pruned = candidates.len();
    for session_id in &candidates {
        delete_session(tx, new.owner(), session_id)?;
    }
    session_reply_allowed(tx, &new.session_id)?;
    insert_metadata(
        tx,
        &SessionMetadata {
            session_id: new.session_id.clone(),
            room_id: new.room_id.clone(),
            user_id: new.user_id.clone(),
            thread_id: new.thread_id.clone(),
            seq,
            preview: String::new(),
            turn_count: 0,
            pinned: false,
            created_at: Timestamp::ZERO,
            updated_at: Timestamp::ZERO,
        },
    )?;
    Ok(Created { seq, pruned })
}

pub(super) struct OwnedSession {
    pub room: String,
    pub user: String,
    pub session: String,
}

pub(super) fn delete(tx: &Tx<'_>, session: &OwnedSession) -> Result<(), Error> {
    let owner = SessionOwner::new(&session.room, &session.user);
    delete_session(tx, owner, &session.session)
}

#[derive(Clone, Copy)]
pub struct PruneLimits {
    pub total: usize,
    pub per_write: std::num::NonZeroUsize,
}

pub struct PrunePlan {
    policy: PrunePolicy,
    overflow: PruneSet,
    stale: PruneSet,
}

impl From<PrunePolicy> for PrunePlan {
    fn from(policy: PrunePolicy) -> Self {
        Self {
            policy,
            overflow: PruneSet::All,
            stale: PruneSet::All,
        }
    }
}

struct Selection {
    overflow: Vec<PrunableSession>,
    stale: Vec<PrunableSession>,
}

impl PrunePolicy {
    pub fn plan(
        self,
        connection: &Connection,
        limits: PruneLimits,
        skip_owner: impl Fn(&str, &str) -> bool,
    ) -> Result<Vec<PrunePlan>, Error> {
        let at = unix_ms(SystemTime::now());
        let candidates =
            PrunePlan::from(self).select((connection, at), limits.total, skip_owner)?;
        let mut overflow = candidates.overflow.as_slice();
        let mut stale = candidates.stale.as_slice();
        let size = limits.per_write.get();
        let mut batches = Vec::new();
        while !overflow.is_empty() || !stale.is_empty() {
            let (excess, rest) = overflow.split_at(overflow.len().min(size));
            overflow = rest;
            let (old, rest) = stale.split_at(stale.len().min(size - excess.len()));
            stale = rest;
            batches.push(PrunePlan {
                policy: self,
                overflow: PruneSet::selected(excess).map_err(Error::Candidates)?,
                stale: PruneSet::selected(old).map_err(Error::Candidates)?,
            });
        }
        Ok(batches)
    }
}

impl PrunePlan {
    fn select(
        &self,
        snapshot: (&Connection, i64),
        limit: usize,
        skip_owner: impl Fn(&str, &str) -> bool,
    ) -> Result<Selection, Error> {
        let (connection, now_ms) = snapshot;
        let eligible = |target: &PrunableSession| {
            is_canonical_target(target) && !skip_owner(&target.room_id, &target.user_id)
        };
        let sweep = |rule, proposed: &PruneSet, slots| {
            let scan = PruneScan {
                connection,
                now_ms,
                proposed,
            };
            if slots == 0 {
                return Ok(Vec::new());
            }
            prunable_sessions(scan, rule, slots, eligible)
        };
        let overflow = sweep(
            PruneRule::Overflow(self.policy.max_count),
            &self.overflow,
            limit,
        )?;
        let ttl = i64::try_from(self.policy.stale_ttl.as_millis()).unwrap_or(i64::MAX);
        let stale = sweep(
            PruneRule::StaleBefore(now_ms.saturating_sub(ttl)),
            &self.stale,
            limit - overflow.len(),
        )?;
        Ok(Selection { overflow, stale })
    }
}

pub fn prune_sessions(
    tx: &Tx<'_>,
    plan: impl Into<PrunePlan>,
    limit: usize,
    skip_owner: impl Fn(&str, &str) -> bool,
) -> Result<usize, Error> {
    let targets = plan.into().select((tx, tx.now_ms()), limit, &skip_owner)?;
    let overflow = delete_batch(tx, &targets.overflow, &skip_owner)?;
    let stale = delete_batch(tx, &targets.stale, &skip_owner)?;
    Ok(overflow + stale)
}

fn is_canonical_target(target: &PrunableSession) -> bool {
    SessionId::is_valid(&target.session_id)
        && !target.room_id.is_empty()
        && target.room_id.trim() == target.room_id
        && !target.user_id.is_empty()
        && target.user_id.trim() == target.user_id
}

fn delete_batch(
    tx: &Tx<'_>,
    targets: &[PrunableSession],
    skip_owner: &impl Fn(&str, &str) -> bool,
) -> Result<usize, Error> {
    let mut deleted = 0;
    for target in targets {
        if skip_owner(&target.room_id, &target.user_id) {
            continue;
        }
        let owner = SessionOwner::new(&target.room_id, &target.user_id);
        delete_session(tx, owner, &target.session_id)?;
        deleted += 1;
    }
    Ok(deleted)
}
