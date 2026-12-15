use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::{self, Connection, OptionalExtension, params};
use tokio::time::Instant;

use super::error::SessionError;
use super::id::SessionId;
use super::memoryv2::memtypes::{Timestamp, exact_f64};
use super::memoryv2::{CatalogTouch, touch_session_catalog};
use super::queries::{
    COUNT_OWNED_SESSIONS, DELETE_EXPIRED_CONTEXT, DELETE_METADATA, DELETE_SESSION_ACTIVE,
    DELETE_SESSION_INDEX, DELETE_SESSION_OWNER, DELETE_SESSION_PARTS, EXPIRE_PINS,
    GET_ACTIVE_SESSION, LIST_EVICTABLE_OWNER_SESSIONS, LIST_OVERFLOW_SESSIONS, LIST_SESSIONS,
    LIST_STALE_UNINDEXED_SESSIONS, OCCUPIES_SESSION_SLOT, PRUNE_CATALOG_ACTIVE,
    PRUNE_CATALOG_INDEX, REFRESH_PINNED_CONTEXT_EXPIRY, SET_PINNED,
};
use super::thread_binding::{ThreadBinding, bind_explicit_thread};
use super::{SessionOwner, write};
use crate::storage::statedb::{StateDb, Tx, unix_ms};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    pub session_id: String,
    pub last_activity: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrunableSession {
    pub room_id: String,
    pub user_id: String,
    pub session_id: String,
}

pub struct Catalog {
    db: Arc<StateDb>,
    session_ttl: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activation {
    ttl_ms: i64,
}

impl Activation {
    pub(crate) fn load(self, tx: &Tx<'_>, binding: &ThreadBinding) -> Result<(), SessionError> {
        if !SessionId::is_valid(&binding.session_id)
            || binding.room_id.is_empty()
            || binding.user_id.is_empty()
        {
            return Err(SessionError::PublicationBlocked);
        }
        if !binding.thread_id.is_empty() {
            bind_explicit_thread(tx, binding)?;
        }
        let owner = SessionOwner::new(&binding.room_id, &binding.user_id);
        self.publish(tx, owner, &binding.session_id).map(drop)
    }

    pub(crate) fn pin(
        self,
        tx: &Tx<'_>,
        session_id: &str,
        pinned: bool,
    ) -> Result<(), SessionError> {
        if !SessionId::is_valid(session_id) {
            return Err(SessionError::InvalidSessionId);
        }
        set_pinned(tx, session_id, pinned, self.ttl_ms / 1000)
    }

    pub(crate) fn publish(
        self,
        tx: &Tx<'_>,
        owner: SessionOwner<'_>,
        session_id: &str,
    ) -> Result<SessionRef, SessionError> {
        if !SessionId::is_valid(session_id) {
            return Err(SessionError::InvalidSessionId);
        }
        let last_activity = Timestamp::from(tx.now()).truncate_seconds();
        let publication = Publication {
            room_id: owner.room_id.trim().to_owned(),
            user_id: owner.user_id.trim().to_owned(),
            session_id: session_id.to_owned(),
            activity: exact_f64(last_activity.unix_seconds()),
            ttl_ms: self.ttl_ms,
        };
        publish(tx, &publication)?;
        Ok(SessionRef {
            session_id: publication.session_id,
            last_activity,
        })
    }
}

pub(super) struct Publication {
    room_id: String,
    user_id: String,
    session_id: String,
    activity: f64,
    ttl_ms: i64,
}

impl Catalog {
    pub const fn new(db: Arc<StateDb>, session_ttl: Duration) -> Self {
        Self { db, session_ttl }
    }

    pub(crate) fn activation(&self) -> Activation {
        Activation {
            ttl_ms: i64::try_from(self.session_ttl.as_millis()).unwrap_or(i64::MAX),
        }
    }

    pub async fn set_active_session(
        &self,
        owner: SessionOwner<'_>,
        session_id: &str,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        let now = Timestamp::from(SystemTime::now()).unix_seconds();
        self.activate(self.publication(owner, session_id, now), deadline)
            .await
    }

    pub(super) async fn activate(
        &self,
        publication: Publication,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        if !SessionId::is_valid(&publication.session_id) {
            return Err(SessionError::InvalidSessionId);
        }
        write(&self.db, deadline, move |tx| publish(tx, &publication)).await
    }

    pub async fn load_session(
        &self,
        binding: &ThreadBinding,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        let binding = binding.normalized();
        let activation = self.activation();
        write(&self.db, deadline, move |tx| activation.load(tx, &binding))
            .await
            .map_err(SessionError::published)
    }

    pub(super) fn publication(
        &self,
        owner: SessionOwner<'_>,
        session_id: &str,
        at: i64,
    ) -> Publication {
        Publication {
            room_id: owner.room_id.trim().to_owned(),
            user_id: owner.user_id.trim().to_owned(),
            session_id: session_id.to_owned(),
            activity: exact_f64(at),
            ttl_ms: self.activation().ttl_ms,
        }
    }

    pub async fn list_sessions(
        &self,
        owner: SessionOwner<'_>,
        limit: usize,
    ) -> Result<Vec<SessionRef>, SessionError> {
        let [room_id, user_id] = owner.trimmed();
        self.db
            .read(move |connection| {
                owned_sessions(connection, SessionOwner::new(&room_id, &user_id), limit)
            })
            .await
    }

    pub fn publish_new(
        &self,
        tx: &Tx<'_>,
        owner: SessionOwner<'_>,
        session_id: &str,
    ) -> Result<SessionRef, SessionError> {
        self.activation().publish(tx, owner, session_id)
    }

    pub async fn get_active_session(
        &self,
        owner: SessionOwner<'_>,
    ) -> Result<Option<String>, SessionError> {
        let [room_id, user_id] = owner.trimmed();
        let now = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                Ok(
                    active_selection(connection, SessionOwner::new(&room_id, &user_id), now)?
                        .map(|selected| selected.session_id),
                )
            })
            .await
    }

    pub async fn pin_session(
        &self,
        session_id: &str,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        self.set_pinned(session_id, true, deadline).await
    }

    pub async fn unpin_session(
        &self,
        session_id: &str,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        self.set_pinned(session_id, false, deadline).await
    }

    async fn set_pinned(
        &self,
        session_id: &str,
        pinned: bool,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        let activation = self.activation();
        let owned = session_id.to_owned();
        write(&self.db, deadline, move |tx| {
            activation.pin(tx, &owned, pinned)
        })
        .await
    }
}

fn publish(tx: &Tx<'_>, publication: &Publication) -> Result<(), SessionError> {
    let touch = CatalogTouch {
        room_id: &publication.room_id,
        user_id: &publication.user_id,
        session_id: &publication.session_id,
        activity: publication.activity,
        ttl_ms: publication.ttl_ms,
        activate: true,
    };
    if touch_session_catalog(tx, &touch)? {
        Ok(())
    } else {
        Err(SessionError::PublicationBlocked)
    }
}

fn delete_session(tx: &Tx<'_>, key: &[String; 3]) -> Result<(), SessionError> {
    let sql = |source| SessionError::sql(&source);
    let [room_id, user_id, session_id] = key;
    let confirmed: bool = tx
        .query_row(
            DELETE_SESSION_OWNER,
            params![room_id, user_id, session_id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if !confirmed {
        return Err(SessionError::DeletionUnconfirmed);
    }
    tx.execute(DELETE_SESSION_PARTS, params![session_id])
        .map_err(sql)?;
    for statement in [DELETE_SESSION_ACTIVE, DELETE_SESSION_INDEX] {
        tx.execute(statement, params![room_id, user_id, session_id])
            .map_err(sql)?;
    }
    Ok(())
}

fn owned_sessions(
    connection: &Connection,
    owner: SessionOwner<'_>,
    limit: usize,
) -> Result<Vec<SessionRef>, SessionError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = |source| SessionError::sql(&source);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let now = unix_ms(SystemTime::now());
    let mut statement = connection.prepare(LIST_SESSIONS).map_err(sql)?;
    let rows = statement
        .query_map(
            params![owner.room_id.trim(), owner.user_id.trim(), limit, now],
            session_ref,
        )
        .map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveSelection {
    pub session_id: String,
    pub activation_id: [u8; 16],
}

pub fn active_selection(
    connection: &Connection,
    owner: SessionOwner<'_>,
    now: i64,
) -> Result<Option<ActiveSelection>, SessionError> {
    connection
        .query_row(
            GET_ACTIVE_SESSION,
            params![owner.room_id, owner.user_id, now],
            |row| {
                Ok(ActiveSelection {
                    session_id: row.get(0)?,
                    activation_id: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(|source| SessionError::sql(&source))
}

pub fn occupies_session_slot(
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
    session_id: &str,
) -> Result<bool, SessionError> {
    tx.query_row(
        OCCUPIES_SESSION_SLOT,
        params![
            owner.room_id.trim(),
            owner.user_id.trim(),
            session_id,
            tx.now_ms()
        ],
        |row| row.get(0),
    )
    .map_err(|source| SessionError::sql(&source))
}

pub fn count_owned_sessions(
    connection: &Connection,
    owner: SessionOwner<'_>,
    now_ms: i64,
) -> Result<usize, SessionError> {
    let count: i64 = connection
        .query_row(
            COUNT_OWNED_SESSIONS,
            params![owner.room_id.trim(), owner.user_id.trim(), now_ms],
            |row| row.get(0),
        )
        .map_err(|source| SessionError::sql(&source))?;
    Ok(usize::try_from(count).unwrap_or_default())
}

pub fn evictable_owner_sessions(
    connection: &Connection,
    owner: SessionOwner<'_>,
    now_ms: i64,
    limit: usize,
) -> Result<Vec<String>, SessionError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = |source| SessionError::sql(&source);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut statement = connection
        .prepare(LIST_EVICTABLE_OWNER_SESSIONS)
        .map_err(sql)?;
    let rows = statement
        .query_map(
            params![owner.room_id.trim(), owner.user_id.trim(), now_ms, limit],
            |row| row.get(0),
        )
        .map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

#[derive(Clone, Copy)]
pub enum PruneRule {
    Overflow(usize),
    StaleBefore(i64),
}

pub enum PruneSet {
    All,
    Empty,
    Keys(String),
}

impl PruneSet {
    pub fn selected(sessions: &[PrunableSession]) -> Result<Self, serde_json::Error> {
        if sessions.is_empty() {
            return Ok(Self::Empty);
        }
        let keys: Vec<_> = sessions
            .iter()
            .map(|row| [&row.room_id, &row.user_id, &row.session_id])
            .collect();
        serde_json::to_string(&keys).map(Self::Keys)
    }
}

#[derive(Clone, Copy)]
pub struct PruneScan<'a> {
    pub connection: &'a Connection,
    pub now_ms: i64,
    pub proposed: &'a PruneSet,
}

pub fn prunable_sessions(
    scan: PruneScan<'_>,
    rule: PruneRule,
    limit: usize,
    eligible: impl Fn(&PrunableSession) -> bool,
) -> Result<Vec<PrunableSession>, SessionError> {
    let proposed = match scan.proposed {
        PruneSet::All => None,
        PruneSet::Empty => return Ok(Vec::new()),
        PruneSet::Keys(json) => Some(json),
    };
    let (query, boundary) = match rule {
        PruneRule::Overflow(0) => return Ok(Vec::new()),
        PruneRule::Overflow(max) => (
            LIST_OVERFLOW_SESSIONS,
            i64::try_from(max).unwrap_or(i64::MAX),
        ),
        PruneRule::StaleBefore(cutoff) => (LIST_STALE_UNINDEXED_SESSIONS, cutoff),
    };
    let sql = |source| SessionError::sql(&source);
    let mut statement = scan.connection.prepare_cached(query).map_err(sql)?;
    let first_page = i64::try_from(limit.saturating_add(128)).unwrap_or(i64::MAX);
    let mut candidates = Vec::new();
    for page in [first_page, -1] {
        let rows = statement
            .query_map(
                params![boundary, scan.now_ms, proposed, page],
                prunable_session,
            )
            .map_err(sql)?;
        let mut seen = 0i64;
        candidates.clear();
        for row in rows {
            seen += 1;
            let target = row.map_err(sql)?;
            if eligible(&target) {
                candidates.push(target);
            }
            if candidates.len() == limit {
                return Ok(candidates);
            }
        }
        if seen < page {
            break;
        }
    }
    Ok(candidates)
}

pub fn delete_owned_session(
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
    session_id: &str,
) -> Result<(), SessionError> {
    if !SessionId::is_valid(session_id) {
        return Err(SessionError::InvalidSessionId);
    }
    let [room_id, user_id] = owner.trimmed();
    delete_session(tx, &[room_id, user_id, session_id.to_owned()])?;
    tx.execute(DELETE_METADATA, params![session_id])
        .map(drop)
        .map_err(|source| SessionError::sql(&source))
}

fn set_pinned(
    tx: &Tx<'_>,
    session_id: &str,
    pinned: bool,
    ttl_seconds: i64,
) -> Result<(), SessionError> {
    let sql = |source| SessionError::sql(&source);
    let now = tx.now_ms();
    let updated = tx
        .execute(SET_PINNED, params![session_id, pinned, now])
        .map_err(sql)?;
    if updated != 1 {
        return Err(SessionError::PublicationBlocked);
    }
    tx.execute(DELETE_EXPIRED_CONTEXT, params![session_id, now])
        .map_err(sql)?;
    tx.execute(
        REFRESH_PINNED_CONTEXT_EXPIRY,
        params![session_id, pinned, ttl_seconds, now],
    )
    .map(drop)
    .map_err(sql)
}

fn session_ref(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRef> {
    let activity = crate::platform::numeric::saturating_i64(row.get::<_, f64>(1)?);
    Ok(SessionRef {
        session_id: row.get(0)?,
        last_activity: Timestamp::from_unix_seconds(activity)
            .ok_or(rusqlite::Error::IntegralValueOutOfRange(1, activity))?,
    })
}

fn prunable_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<PrunableSession> {
    Ok(PrunableSession {
        room_id: row.get(0)?,
        user_id: row.get(1)?,
        session_id: row.get(2)?,
    })
}

pub fn prune_expired(tx: &Tx<'_>, limit: usize) -> Result<usize, SessionError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut count = 0_i64;
    for statement in [PRUNE_CATALOG_ACTIVE, PRUNE_CATALOG_INDEX, EXPIRE_PINS] {
        if count == limit {
            break;
        }
        let affected = tx
            .execute(statement, params![limit - count, tx.now_ms()])
            .map_err(|source| SessionError::sql(&source))?;
        count += i64::try_from(affected).unwrap_or(i64::MAX);
    }
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}
