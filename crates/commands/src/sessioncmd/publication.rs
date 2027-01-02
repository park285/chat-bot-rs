use std::sync::Arc;

use chatbot_draw::DrawTurn;
use chatbot_features::types::{MessageContext, SessionPlan};
use chatbot_quota::usage::{self, Reply, Submission, session_reply_allowed};
use chatbot_session::planning::Work;
use chatbot_session::{
    Exchange, SessionError, SessionOwner, Store, active_selection, resolve_thread, turn_applied,
};
use chatbot_state::storage::statedb::Tx;
use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::transaction::{self, NewSession};
use super::{controller::Controller, error::Error, runtime::Runtime};

impl<R: Runtime> Controller<R> {
    pub async fn record_draw(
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
    publish_draw(plan, tx, meta, protected)?;
    let exchange = Exchange {
        session_id,
        room_id: &meta.room_id,
        user_id: &meta.user_id,
        prompt: &turn.prompt,
        answer: &turn.answer,
        idempotency_key: &meta.canonical_message_id,
        usage: chatbot_provider::ai::TokenUsage::default(),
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

pub fn submission(plan: SessionPlan, reply: Reply) -> Submission {
    Submission {
        reply,
        claim: None,
        publish: Some(Box::new(move |tx, reply| {
            let Some(answer) = reply.content.answer() else {
                return Err(usage::Error::Invalid("expected answer"));
            };
            let owner = SessionOwner::new(&reply.room_id, &reply.user_id);
            publish_answer(&plan, tx, owner, &answer.active_session_id).map_err(publication_error)
        })),
    }
}

fn selected(
    plan: &SessionPlan,
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
) -> Result<Option<String>, Error> {
    if plan.target.scope.is_empty() {
        return Ok(active_selection(tx, owner, tx.now_ms())?.map(|active| active.session_id));
    }
    match resolve_thread(tx, owner, &plan.target.scope, tx.now_ms()) {
        Ok(found) => Ok(Some(found.metadata.session_id)),
        Err(SessionError::MetadataNotFound) => Ok(None),
        Err(error) => Err(Error::Session(error)),
    }
}

fn new_session(plan: &SessionPlan, owner: SessionOwner<'_>, session_id: &str) -> NewSession {
    NewSession {
        room_id: owner.room_id.to_owned(),
        user_id: owner.user_id.to_owned(),
        thread_id: plan.target.scope.clone(),
        session_id: session_id.to_owned(),
        max_count: plan.max_count,
    }
}

fn publish_answer(
    plan: &SessionPlan,
    tx: &Tx<'_>,
    owner: SessionOwner<'_>,
    session_id: &str,
) -> Result<(), Error> {
    if plan.target.id != session_id {
        return Err(Error::ScopeMismatch);
    }
    match selected(plan, tx, owner)? {
        None if plan.target.creating => {
            let draw = plan.pending.get(owner, Work::Draw);
            let protected = draw.as_ref().map(|target| target.id.as_str());
            transaction::create(
                tx,
                &new_session(plan, owner, session_id),
                protected.as_slice(),
            )?;
        }
        Some(selected) if selected == session_id => {
            session_reply_allowed(tx, session_id)?;
        }
        _ => return Err(Error::ScopeMismatch),
    }
    plan.activation.publish(tx, owner, session_id)?;
    Ok(())
}

fn publish_draw(
    plan: &SessionPlan,
    tx: &Tx<'_>,
    meta: &MessageContext,
    protected: Option<&str>,
) -> Result<(), Error> {
    let owner = owner(meta);
    let session_id = &meta.active_session_id;
    if plan.target.id != *session_id {
        return Err(Error::ScopeMismatch);
    }
    let newer = plan.target.newer_selection(tx, owner)?;
    let preserve = newer.as_ref();
    if plan.target.creating {
        let bound = if plan.target.scope.is_empty() {
            None
        } else {
            selected(plan, tx, owner)?
        };
        match bound {
            None => {
                let keep: Vec<_> = protected
                    .into_iter()
                    .chain(preserve.map(|selection| selection.session_id.as_str()))
                    .collect();
                transaction::create(tx, &new_session(plan, owner, session_id), &keep)?;
            }
            Some(found) if found == *session_id => {}
            Some(_) => return Err(Error::ScopeMismatch),
        }
    }
    if preserve.is_none() {
        plan.activation.publish(tx, owner, session_id)?;
    }
    Ok(())
}

pub(super) fn owner(context: &MessageContext) -> SessionOwner<'_> {
    SessionOwner::new(&context.room_id, &context.user_id)
}
