use std::time::Duration;

use crate::bot::usage::{begin_session_deletion, complete_session_deletion, session_reply_allowed};
use crate::session::memoryv2::memtypes::Timestamp;
use crate::session::{
    Catalog, PrunableSession, SessionId, SessionMetadata, SessionOwner, allocate_seq,
    count_owned_sessions, delete_owned_session, evictable_owner_sessions, insert_metadata,
    overflow_sessions, stale_unindexed_sessions,
};
use crate::storage::statedb::Tx;

use super::Error;

pub(super) struct NewSession {
    pub room_id: String,
    pub user_id: String,
    pub thread_id: String,
    pub session_id: String,
    pub max_count: usize,
}

impl NewSession {
    fn owner(&self) -> SessionOwner<'_> {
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

fn prune_for_create(
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
    max_count: usize,
) -> Result<usize, Error> {
    if max_count == 0 {
        return Ok(0);
    }
    let now = tx.now_ms();
    let count = count_owned_sessions(tx, owner, now)?;
    if count < max_count {
        return Ok(0);
    }
    let excess = count - (max_count - 1);
    let candidates = evictable_owner_sessions(tx, owner, now, excess)?;
    if candidates.len() < excess {
        return Err(Error::MaxCount(max_count));
    }
    for session_id in &candidates {
        delete_session(tx, owner, session_id)?;
    }
    Ok(candidates.len())
}

pub(super) fn create(tx: &Tx<'_>, catalog: &Catalog, new: &NewSession) -> Result<Created, Error> {
    let seq = allocate_seq(tx, new.owner())?;
    let pruned = prune_for_create(tx, new.owner(), new.max_count)?;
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
    catalog.publish_new(tx, new.owner(), &new.session_id)?;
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

pub fn prune_sessions(
    tx: &Tx<'_>,
    policy: PrunePolicy,
    limit: usize,
    skip_owner: impl Fn(&str, &str) -> bool,
) -> Result<usize, Error> {
    if limit == 0 {
        return Ok(0);
    }
    let now = tx.now_ms();
    let overflow = overflow_sessions(tx, policy.max_count, now, limit)?;
    let mut pruned = delete_batch(tx, &overflow, &skip_owner)?;
    if pruned < limit {
        let ttl_ms = i64::try_from(policy.stale_ttl.as_millis()).unwrap_or(i64::MAX);
        let cutoff = now.saturating_sub(ttl_ms);
        let stale = stale_unindexed_sessions(tx, cutoff, now, limit - pruned)?;
        pruned += delete_batch(tx, &stale, &skip_owner)?;
    }
    Ok(pruned)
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
        if !is_canonical_target(target) {
            tracing::warn!(
                room = %target.room_id,
                session_id = %target.session_id,
                "session_prune_skipped_non_canonical_row"
            );
            continue;
        }
        let owner = SessionOwner::new(&target.room_id, &target.user_id);
        delete_session(tx, owner, &target.session_id)?;
        deleted += 1;
    }
    Ok(deleted)
}
