use std::time::SystemTime;

use sqlitedb::rusqlite::{Connection, OptionalExtension, params};
use tokio::time::Instant;

use super::error::SessionError;
use super::metadata::{MetadataRepo, SessionMetadata, metadata_row};
use super::queries::{
    BIND_THREAD_STATE, DELETE_IMPLICIT_THREAD_BINDING, EVICT_THREAD_BINDINGS,
    INSERT_THREAD_BINDING, PROMOTE_THREAD_BINDING, RESOLVE_THREAD,
};
use super::{SessionOwner, write};
use crate::storage::statedb::{Tx, unix_ms};

pub const THREAD_BINDINGS_PER_OWNER: i64 = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadBinding {
    pub room_id: String,
    pub user_id: String,
    pub thread_id: String,
    pub session_id: String,
}

impl ThreadBinding {
    pub(super) fn normalized(&self) -> Self {
        Self {
            room_id: self.room_id.trim().to_owned(),
            user_id: self.user_id.trim().to_owned(),
            thread_id: self.thread_id.trim().to_owned(),
            session_id: self.session_id.trim().to_owned(),
        }
    }

    fn validated(&self) -> Result<Self, SessionError> {
        let binding = self.normalized();
        if [
            &binding.room_id,
            &binding.user_id,
            &binding.thread_id,
            &binding.session_id,
        ]
        .iter()
        .any(|field| field.is_empty())
        {
            return Err(SessionError::ThreadBindingIncomplete);
        }
        Ok(binding)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadResolutionSource {
    ExactMetadata,
    DurableBinding,
    ImplicitReply,
}

impl ThreadResolutionSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExactMetadata => "exact_metadata",
            Self::DurableBinding => "durable_binding",
            Self::ImplicitReply => "implicit_reply",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::ExactMetadata,
            Self::DurableBinding,
            Self::ImplicitReply,
        ]
        .into_iter()
        .find(|source| source.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadResolution {
    pub metadata: SessionMetadata,
    pub source: ThreadResolutionSource,
}

impl MetadataRepo {
    pub async fn resolve_thread(
        &self,
        owner: SessionOwner<'_>,
        thread_id: &str,
    ) -> Result<ThreadResolution, SessionError> {
        let [room_id, user_id] = owner.trimmed();
        let key = [room_id, user_id, thread_id.trim().to_owned()];
        if key.iter().any(String::is_empty) {
            return Err(SessionError::MetadataNotFound);
        }
        let now = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                let [room_id, user_id, thread_id] = key;
                resolve_thread(
                    connection,
                    SessionOwner::new(&room_id, &user_id),
                    &thread_id,
                    now,
                )
            })
            .await
    }

    pub async fn bind_thread(
        &self,
        binding: &ThreadBinding,
        deadline: Option<Instant>,
    ) -> Result<bool, SessionError> {
        let binding = binding.validated()?;
        write(&self.db, deadline, move |tx| {
            bind_explicit_thread(tx, &binding)
        })
        .await
    }
}

pub fn resolve_thread(
    connection: &Connection,
    owner: SessionOwner<'_>,
    thread_id: &str,
    now: i64,
) -> Result<ThreadResolution, SessionError> {
    let (metadata, source) = connection
        .query_row(
            RESOLVE_THREAD,
            params![owner.room_id, owner.user_id, thread_id, now],
            |row| Ok((metadata_row(row)?, row.get::<_, String>(10)?)),
        )
        .optional()
        .map_err(|source| SessionError::sql(&source))?
        .ok_or(SessionError::MetadataNotFound)?;
    let source =
        ThreadResolutionSource::parse(&source).ok_or(SessionError::UnknownResolutionSource)?;
    Ok(ThreadResolution { metadata, source })
}

pub fn bind_reply_thread(tx: &Tx<'_>, binding: &ThreadBinding) -> Result<(), SessionError> {
    let binding = binding.validated()?;
    bind_thread(tx, &binding).map(drop)
}

pub(super) fn bind_explicit_thread(
    tx: &Tx<'_>,
    binding: &ThreadBinding,
) -> Result<bool, SessionError> {
    let sql = |source| SessionError::sql(&source);
    let ThreadBinding {
        room_id,
        user_id,
        thread_id,
        session_id,
    } = binding;
    let replaced = tx
        .execute(
            DELETE_IMPLICIT_THREAD_BINDING,
            params![room_id, user_id, thread_id],
        )
        .map_err(sql)?;
    let created = bind_thread(tx, binding)?;
    let promoted = tx
        .execute(
            PROMOTE_THREAD_BINDING,
            params![room_id, user_id, thread_id, session_id],
        )
        .map_err(sql)?;
    Ok(created || replaced > 0 || promoted > 0)
}

type BindState = (bool, Option<String>, Option<String>);

fn bind_thread(tx: &Tx<'_>, binding: &ThreadBinding) -> Result<bool, SessionError> {
    let sql = |source| SessionError::sql(&source);
    let ThreadBinding {
        room_id,
        user_id,
        thread_id,
        session_id,
    } = binding;
    let (owner, exact, bound): BindState = tx
        .query_row(
            BIND_THREAD_STATE,
            params![room_id, user_id, thread_id, session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql)?;
    if !owner {
        return Err(SessionError::ThreadBindingOwnerUnavailable);
    }
    if let Some(existing) = exact.or(bound) {
        return if &existing == session_id {
            Ok(false)
        } else {
            Err(SessionError::ThreadBindingConflict)
        };
    }
    tx.execute(
        EVICT_THREAD_BINDINGS,
        params![room_id, user_id, THREAD_BINDINGS_PER_OWNER - 1],
    )
    .map_err(sql)?;
    tx.execute(
        INSERT_THREAD_BINDING,
        params![room_id, user_id, thread_id, session_id, tx.now_ms()],
    )
    .map_err(sql)?;
    Ok(true)
}
