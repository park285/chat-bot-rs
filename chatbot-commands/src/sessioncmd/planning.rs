use std::sync::Arc;

use chatbot_features::types::{MessageContext, SessionPlan};
use chatbot_features::usage::session_reply_allowed;
use chatbot_state::session::planning::{Pending, SessionTarget, Work};
use chatbot_state::session::{
    ActiveSelection, SessionError, SessionId, SessionMetadata, SessionOwner,
    ThreadResolutionSource, active_selection, metadata_by_ids, occupies_session_slot,
    resolve_thread,
};
use chatbot_state::storage::statedb::Tx;
use sqlitedb::WriteOptions;

use super::transaction::{Capacity, evictions};
use super::{Controller, Error, Runtime};

struct Request {
    room: String,
    user: String,
    message: String,
    scope: String,
    work: Work,
    max_count: usize,
}

struct Selection {
    target: Arc<SessionTarget>,
    origin: Option<String>,
}

impl Request {
    fn owner(&self) -> SessionOwner<'_> {
        SessionOwner::new(&self.room, &self.user)
    }

    fn plan(self, tx: &Tx<'_>, pending: &Pending) -> Result<Selection, Error> {
        let previous_active = match self.work {
            Work::Draw => active_selection(tx, self.owner(), tx.now_ms())?,
            Work::Ask => None,
        };
        let other = pending.get(self.owner(), self.work.other());
        let found = self.lookup(tx, previous_active.as_ref())?;
        let origin = found
            .as_ref()
            .map_or(self.scope.as_str(), |row| &row.thread_id);
        let origin = MessageContext::trimmed_non_empty(origin);
        let creating = found.is_none();
        let id = match found {
            Some(row) => row.session_id,
            None => self.proposal(tx, other.as_deref())?,
        };
        session_reply_allowed(tx, &id)?;
        let target = Arc::new(SessionTarget {
            id,
            scope: self.scope.clone(),
            creating,
            previous_active,
        });
        let pair = match self.work {
            Work::Ask => Concurrent {
                ask: Some(&target),
                draw: other.as_deref(),
            },
            Work::Draw => Concurrent {
                ask: other.as_deref(),
                draw: Some(&target),
            },
        };
        pair.check_capacity(tx, self.owner(), self.max_count)?;
        pending.register(self.owner(), self.work, &target);
        Ok(Selection { target, origin })
    }

    fn lookup(
        &self,
        tx: &Tx<'_>,
        active: Option<&ActiveSelection>,
    ) -> Result<Option<SessionMetadata>, Error> {
        let metadata = if self.scope.is_empty() {
            let Some(active) = active else {
                return Ok(None);
            };
            let rows = metadata_by_ids(tx, std::slice::from_ref(&active.session_id), tx.now_ms())?;
            let Some(row) = rows.into_iter().next() else {
                return Ok(None);
            };
            row
        } else {
            let found = match resolve_thread(tx, self.owner(), &self.scope, tx.now_ms()) {
                Err(SessionError::MetadataNotFound) => return Ok(None),
                result => result?,
            };
            if found.source == ThreadResolutionSource::ExactMetadata
                && found.metadata.thread_id.trim() != self.scope
            {
                return Err(Error::ExactThreadMismatch);
            }
            found.metadata
        };
        if metadata.room_id != self.room || metadata.user_id != self.user {
            return Err(Error::ScopeMismatch);
        }
        Ok(Some(metadata))
    }

    fn proposal(&self, tx: &Tx<'_>, other: Option<&SessionTarget>) -> Result<String, Error> {
        let reserved = match self.work {
            Work::Draw => chatbot_features::quota::reserved_session(
                tx,
                &self.message,
                &self.room,
                &self.user,
            )?,
            Work::Ask => None,
        };
        if let Some(shared) = other.filter(|plan| plan.creating && plan.scope == self.scope) {
            if reserved.as_ref().is_some_and(|id| *id != shared.id) {
                return Err(Error::ScopeMismatch);
            }
            return Ok(shared.id.clone());
        }
        if let Some(id) = reserved {
            return Ok(id);
        }
        Ok(SessionId::generate()
            .map_err(Error::SessionId)?
            .into_inner())
    }
}

impl<R: Runtime> Controller<R> {
    pub async fn resolve_question_session(
        &self,
        context: &mut MessageContext,
    ) -> Result<(), Error> {
        let scope = [
            context.observed_thread_id.trim(),
            context.session_thread_key().unwrap_or_default(),
            context.chat_log_id.trim(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::MissingThreadIdentity)?;
        self.plan(context, scope, Work::Ask).await
    }

    pub async fn plan_draw(&self, context: &mut MessageContext) -> Result<(), Error> {
        let scope = context.session_thread_key().unwrap_or_default().to_owned();
        self.plan(context, scope, Work::Draw).await
    }

    async fn plan(
        &self,
        context: &mut MessageContext,
        scope: String,
        work: Work,
    ) -> Result<(), Error> {
        let request = Request {
            room: context.room_id.clone(),
            user: context.user_id.clone(),
            message: context.canonical_message_id.clone(),
            scope,
            work,
            max_count: self.limits.max_count,
        };
        let pending = Arc::clone(&self.pending);
        let selected = self
            .stores
            .db
            .write(WriteOptions::default(), move |tx| {
                request.plan(tx, &pending)
            })
            .await
            .map_err(Error::from_write)?;
        context.active_session_id.clone_from(&selected.target.id);
        context.session_origin_thread_id = selected.origin;
        context.session_plan = Some(SessionPlan {
            target: selected.target,
            pending: Arc::clone(&self.pending),
            max_count: self.limits.max_count,
            activation: self.stores.catalog.activation(),
        });
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Load,
    Pin,
}

struct Concurrent<'a> {
    ask: Option<&'a SessionTarget>,
    draw: Option<&'a SessionTarget>,
}

impl Concurrent<'_> {
    fn check_capacity(
        &self,
        tx: &Tx<'_>,
        owner: SessionOwner<'_>,
        limit: usize,
    ) -> Result<(), Error> {
        if limit == 0 {
            return Ok(());
        }
        let mut slots = 0;
        let mut keep = Vec::with_capacity(3);
        for target in [self.ask, self.draw].into_iter().flatten() {
            let id = target.id.as_str();
            if !keep.contains(&id) {
                slots += usize::from(!occupies_session_slot(tx, owner, id)?);
                keep.push(id);
            }
        }
        if slots == 0 {
            return Ok(());
        }
        let newer = match self.draw {
            Some(target) => target.newer_selection(tx, owner)?,
            None => None,
        };
        if let Some(selection) = &newer {
            keep.push(&selection.session_id);
        }
        let capacity = Capacity {
            slots,
            protected: &keep,
        };
        evictions(tx, owner, limit, capacity).map(drop)
    }
}

impl<R: Runtime> Controller<R> {
    pub(super) async fn change_session(
        &self,
        binding: chatbot_state::session::ThreadBinding,
        change: Change,
    ) -> Result<(), Error> {
        let pending = Arc::clone(&self.pending);
        let activation = self.stores.catalog.activation();
        let limit = self.limits.max_count;
        self.stores
            .db
            .write(WriteOptions::default(), move |tx| {
                let owner = SessionOwner::new(&binding.room_id, &binding.user_id);
                match change {
                    Change::Load => activation.load(tx, &binding)?,
                    Change::Pin => activation.pin(tx, &binding.session_id, true)?,
                }
                let ask = pending.get(owner, Work::Ask);
                let draw = pending.get(owner, Work::Draw);
                Concurrent {
                    ask: ask.as_deref(),
                    draw: draw.as_deref(),
                }
                .check_capacity(tx, owner, limit)
            })
            .await
            .map_err(Error::from_write)
    }
}
