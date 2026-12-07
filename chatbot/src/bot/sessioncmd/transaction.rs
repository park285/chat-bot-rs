use crate::bot::usage::{begin_session_deletion, complete_session_deletion, session_reply_allowed};
use crate::session::memoryv2::memtypes::Timestamp;
use crate::session::{
    Catalog, SessionMetadata, SessionOwner, allocate_seq, delete_owned_session, insert_metadata,
    owned_sessions,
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

pub(super) fn create(tx: &Tx<'_>, catalog: &Catalog, new: &NewSession) -> Result<i64, Error> {
    if new.max_count > 0 && owned_sessions(tx, new.owner(), new.max_count)?.len() >= new.max_count {
        return Err(Error::MaxCount(new.max_count));
    }
    let seq = allocate_seq(tx, new.owner())?;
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
    Ok(seq)
}

pub(super) struct OwnedSession {
    pub room: String,
    pub user: String,
    pub session: String,
}

pub(super) fn delete(tx: &Tx<'_>, session: &OwnedSession) -> Result<(), Error> {
    let owner = SessionOwner::new(&session.room, &session.user);
    begin_session_deletion(tx, &session.session)?;
    delete_owned_session(tx, owner, &session.session)?;
    complete_session_deletion(tx, &session.session)?;
    Ok(())
}
