use std::sync::Arc;

use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::transaction::{self, NewSession};
use super::{Controller, Error, Runtime, owner};
use crate::bot::draw::DrawTurn;
use crate::bot::types::{MessageContext, SessionPlan};
use crate::bot::usage::{self, Reply, Submission, session_reply_allowed};
use crate::session::planning::Work;
use crate::session::{
    Exchange, SessionError, SessionOwner, Store, active_selection, resolve_thread, turn_applied,
};
use crate::storage::statedb::Tx;

impl<R: Runtime> Controller<R> {
    pub(crate) async fn record_draw(
        &self,
        store: &Store,
        turn: DrawTurn,
        deadline: Instant,
    ) -> Result<(), Error> {
        let pending = Arc::clone(&self.pending);
        let sid = turn.context.active_session_id.clone();
        let memory = store.clone();
        let options = WriteOptions {
            priority: Priority::High,
            deadline: Some(deadline),
        };
        self.stores
            .db
            .write(options, move |tx| {
                let ask = pending.get(owner(&turn.context), Work::Ask);
                record_draw(
                    tx,
                    &turn,
                    &memory,
                    ask.as_ref().map(|target| target.id.as_str()),
                )
            })
            .await
            .map_err(Error::from_write)?;
        store.schedule_compaction(&sid);
        Ok(())
    }
}

fn record_draw(
    tx: &Tx<'_>,
    turn: &DrawTurn,
    store: &Store,
    protected: Option<&str>,
) -> Result<(), Error> {
    let meta = &turn.context;
    if !turn.operation.owns_session(tx, meta)? {
        return Err(Error::ScopeMismatch);
    }
    let plan = meta.session_plan.as_ref().ok_or(Error::ScopeMismatch)?;
    let session_id = &meta.active_session_id;
    session_reply_allowed(tx, session_id)?;
    if turn_applied(tx, session_id, &meta.canonical_message_id)? {
        return Ok(());
    }
    plan.publish_draw(tx, meta, protected)?;
    let exchange = Exchange {
        session_id,
        room_id: &meta.room_id,
        user_id: &meta.user_id,
        prompt: &turn.prompt,
        answer: &turn.answer,
        idempotency_key: &meta.canonical_message_id,
        usage: crate::ai::TokenUsage::default(),
        model: "",
        persona: None,
    };
    store.record_turn(tx, &exchange)?;
    Ok(())
}

fn publication_error(error: Error) -> usage::Error {
    match error {
        Error::Replies(source) => source,
        Error::Session(source) if source.is_thread_binding_permanent() => {
            usage::Error::Binding(source)
        }
        error => usage::Error::Publication(Box::new(error)),
    }
}

impl SessionPlan {
    pub(crate) fn submission(self, reply: Reply) -> Submission {
        Submission {
            reply,
            claim: None,
            publish: Some(Box::new(move |tx, reply| {
                let Some(answer) = reply.content.answer() else {
                    return Err(usage::Error::Invalid("expected answer"));
                };
                let owner = SessionOwner::new(&reply.room_id, &reply.user_id);
                self.publish_answer(tx, owner, &answer.active_session_id)
                    .map_err(publication_error)
            })),
        }
    }

    fn selected(&self, tx: &Tx<'_>, owner: SessionOwner<'_>) -> Result<Option<String>, Error> {
        if self.target.scope.is_empty() {
            return Ok(active_selection(tx, owner, tx.now_ms())?.map(|active| active.session_id));
        }
        match resolve_thread(tx, owner, &self.target.scope, tx.now_ms()) {
            Ok(found) => Ok(Some(found.metadata.session_id)),
            Err(SessionError::MetadataNotFound) => Ok(None),
            Err(error) => Err(Error::Session(error)),
        }
    }

    fn new_session(&self, owner: SessionOwner<'_>, session_id: &str) -> NewSession {
        NewSession {
            room_id: owner.room_id.to_owned(),
            user_id: owner.user_id.to_owned(),
            thread_id: self.target.scope.clone(),
            session_id: session_id.to_owned(),
            max_count: self.max_count,
        }
    }

    fn publish_answer(
        &self,
        tx: &Tx<'_>,
        owner: SessionOwner<'_>,
        session_id: &str,
    ) -> Result<(), Error> {
        if self.target.id != session_id {
            return Err(Error::ScopeMismatch);
        }
        match self.selected(tx, owner)? {
            None if self.target.creating => {
                let draw = self.pending.get(owner, Work::Draw);
                let protected = draw.as_ref().map(|target| target.id.as_str());
                transaction::create(
                    tx,
                    &self.new_session(owner, session_id),
                    protected.as_slice(),
                )?;
            }
            Some(selected) if selected == session_id => {
                session_reply_allowed(tx, session_id)?;
            }
            _ => return Err(Error::ScopeMismatch),
        }
        self.activation.publish(tx, owner, session_id)?;
        Ok(())
    }

    fn publish_draw(
        &self,
        tx: &Tx<'_>,
        meta: &MessageContext,
        protected: Option<&str>,
    ) -> Result<(), Error> {
        let owner = owner(meta);
        let session_id = &meta.active_session_id;
        if self.target.id != *session_id {
            return Err(Error::ScopeMismatch);
        }
        let newer = self.target.newer_selection(tx, owner)?;
        let preserve = newer.as_ref();
        if self.target.creating {
            let bound = if self.target.scope.is_empty() {
                None
            } else {
                self.selected(tx, owner)?
            };
            match bound {
                None => {
                    let keep: Vec<_> = protected
                        .into_iter()
                        .chain(preserve.map(|selection| selection.session_id.as_str()))
                        .collect();
                    transaction::create(tx, &self.new_session(owner, session_id), &keep)?;
                }
                Some(found) if found == *session_id => {}
                Some(_) => return Err(Error::ScopeMismatch),
            }
        }
        if preserve.is_none() {
            self.activation.publish(tx, owner, session_id)?;
        }
        Ok(())
    }
}
