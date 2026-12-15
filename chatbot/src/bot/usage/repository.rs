use std::sync::Arc;
use std::time::SystemTime;

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use super::error::Error;
use super::queries::{
    BLOCK_REPLY, CANCEL_SESSION_REPLIES, COMMIT_SESSION_DELETION, DAILY_USAGE, DELETION_STATE,
    FINALIZE_STAGED_USAGE, HAS_REPLY, LOAD_REPLY, MARK_REPLY_DELIVERED, PREPARE_SESSION_DELETION,
    RESERVE_USAGE, STAGE_REPLY,
};
use super::reply::{Columns, Reply, StoredReply, StoredRow, Tokens};
use crate::bot::quota::kst_today;
use crate::bot::types::date_only;
use crate::session::{ThreadBinding, bind_reply_thread};
use crate::storage::delivery::CLEAR_REPLY;
use crate::storage::statedb::{StateDb, Tx};
use crate::storage::webhook_inbox::EffectClaim;

const DELETING: &str = "deleting";
const DELETED: &str = "deleted";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DailyUsage {
    pub used_date: Date,
    pub tokens: u64,
}

type Publication = Box<dyn FnOnce(&Tx<'_>, &Reply) -> Result<(), Error> + Send>;

pub struct Submission {
    pub(crate) claim: Option<Arc<EffectClaim>>,
    pub(crate) reply: Reply,
    pub(crate) publish: Option<Publication>,
}

impl From<Reply> for Submission {
    fn from(reply: Reply) -> Self {
        Self {
            reply,
            publish: None,
            claim: None,
        }
    }
}

pub struct SettlementOptions {
    pub(crate) claim: Option<Arc<EffectClaim>>,
    pub(crate) write: WriteOptions,
}

impl From<WriteOptions> for SettlementOptions {
    fn from(write: WriteOptions) -> Self {
        Self { claim: None, write }
    }
}

#[derive(Clone)]
pub struct Repository {
    db: Arc<StateDb>,
    clock: fn() -> SystemTime,
}

impl Repository {
    pub fn new(db: Arc<StateDb>) -> Self {
        Self {
            db,
            clock: SystemTime::now,
        }
    }

    #[must_use]
    pub const fn with_clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    pub async fn stage_reply(
        &self,
        submission: impl Into<Submission>,
        options: WriteOptions,
    ) -> Result<StoredReply, Error> {
        let mut submission = submission.into();
        submission.reply = submission.reply.normalized()?;
        let columns = submission.reply.columns()?;
        let used_date = date_only(kst_today((self.clock)()));
        self.db
            .write(options, move |tx| {
                stage(tx, submission, &columns, &used_date)
            })
            .await
            .map_err(Error::from_write)
    }

    pub async fn has_reply(&self, canonical_message_id: &str) -> Result<bool, Error> {
        let id = canonical_message_id.trim().to_owned();
        if id.is_empty() {
            return Ok(false);
        }
        self.db
            .read(move |connection| {
                connection
                    .query_row(HAS_REPLY, [id], |row| row.get(0))
                    .map_err(Error::sql("check question reply"))
            })
            .await
    }

    pub async fn load_reply(
        &self,
        canonical_message_id: &str,
    ) -> Result<Option<StoredReply>, Error> {
        let id = canonical_message_id.trim().to_owned();
        if id.is_empty() {
            return Ok(None);
        }
        self.db
            .read(move |connection| {
                connection
                    .query_row(LOAD_REPLY, [&id], StoredRow::read)
                    .optional()
                    .map_err(Error::sql("load question reply"))?
                    .map(StoredRow::into_stored)
                    .transpose()
            })
            .await
    }

    pub async fn mark_reply_delivered(
        &self,
        canonical_message_id: &str,
        options: WriteOptions,
    ) -> Result<(), Error> {
        self.transition(
            canonical_message_id,
            QuestionSettlement::Delivered,
            options.into(),
        )
        .await
    }

    pub async fn block_reply(
        &self,
        canonical_message_id: &str,
        options: WriteOptions,
    ) -> Result<(), Error> {
        self.transition(
            canonical_message_id,
            QuestionSettlement::Blocked,
            options.into(),
        )
        .await
    }

    pub async fn clear_reply(
        &self,
        canonical_message_id: &str,
        options: WriteOptions,
    ) -> Result<(), Error> {
        self.transition(
            canonical_message_id,
            QuestionSettlement::Cleared,
            options.into(),
        )
        .await
    }

    pub(crate) async fn transition(
        &self,
        canonical_message_id: &str,
        transition: QuestionSettlement,
        options: SettlementOptions,
    ) -> Result<(), Error> {
        let id = required(canonical_message_id, "canonical message id is required")?;
        self.db
            .write(options.write, move |tx| {
                require_owner(tx, &id, options.claim.as_deref())?;
                transition.apply(tx, &id)
            })
            .await
            .map_err(Error::from_write)
    }

    pub async fn daily_usage(&self, user_id: &str) -> Result<DailyUsage, Error> {
        let user_id = required(user_id, "user id is required")?;
        let used_date = kst_today((self.clock)());
        let date = date_only(used_date);
        let tokens: i64 = self
            .db
            .read(move |connection| {
                connection
                    .query_row(DAILY_USAGE, params![user_id, date], |row| row.get(0))
                    .map_err(Error::sql("get daily AI usage"))
            })
            .await?;
        let tokens = u64::try_from(tokens).map_err(|_| Error::Corrupt("negative daily usage"))?;
        Ok(DailyUsage { used_date, tokens })
    }

    pub async fn check_session_reply_allowed(&self, session_id: &str) -> Result<(), Error> {
        let session_id = session_id.trim().to_owned();
        if session_id.is_empty() {
            return Ok(());
        }
        self.db
            .read(move |connection| session_reply_allowed(connection, &session_id))
            .await
    }
}

fn required(value: &str, missing: &'static str) -> Result<String, Error> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid(missing));
    }
    Ok(trimmed.to_owned())
}

fn require_owner(tx: &Tx<'_>, id: &str, claim: Option<&EffectClaim>) -> Result<(), Error> {
    if let Some(claim) = claim
        && claim
            .current_id(tx, id, tx.now_ms())
            .map_err(Error::sql("check inbox claim for reply"))?
            .is_none()
    {
        return Err(Error::ClaimLost);
    }
    Ok(())
}

fn stage(
    tx: &Tx<'_>,
    submission: Submission,
    columns: &Columns,
    used_date: &str,
) -> Result<StoredReply, Error> {
    let Submission {
        reply,
        publish,
        claim,
    } = submission;
    require_owner(tx, &reply.canonical_message_id, claim.as_deref())?;
    guard_stage(tx, &columns.active_session_id)?;
    let inserted = insert(tx, &reply, columns)? == 1;
    let stored = load(tx, &reply.canonical_message_id)?
        .ok_or(Error::Corrupt("staged reply is not readable after insert"))?;
    if inserted && !stored.state.is_terminal() {
        if let Some(publish) = publish
            && stored.reply.content.answer().is_some()
        {
            publish(tx, &stored.reply)?;
        }
        bind_thread(tx, &stored)?;
    }
    reserve(tx, &stored, used_date)?;
    Ok(stored)
}

fn guard_stage(tx: &Tx<'_>, session_id: &str) -> Result<(), Error> {
    if session_id.is_empty() {
        return Ok(());
    }
    let state: Option<String> = tx
        .query_row(DELETION_STATE, [session_id], |row| row.get(0))
        .optional()
        .map_err(Error::sql("read staged question reply session deletion"))?;
    if state.as_deref() == Some(DELETING) {
        return Err(Error::SessionDeletionInProgress);
    }
    Ok(())
}

fn insert(tx: &Tx<'_>, reply: &Reply, columns: &Columns) -> Result<usize, Error> {
    let [input, output, total, cached_input, reasoning_output] = columns.tokens;
    tx.execute(
        STAGE_REPLY,
        params![
            reply.canonical_message_id,
            reply.user_id,
            reply.room_id,
            reply.thread_id,
            reply.thread_scope,
            reply.client_request_id,
            reply.reply_text,
            columns.storage_text,
            columns.artifact_format,
            columns.artifact_file_name,
            columns.artifact_content_type,
            columns.artifact_content,
            input,
            output,
            total,
            cached_input,
            reasoning_output,
            columns.model,
            columns.active_session_id,
            columns.session_thread_id,
            columns.kind,
            reply.rich_text,
            tx.now_ms(),
            columns.persona,
            columns.image_prompt,
        ],
    )
    .map_err(Error::sql("stage question reply"))
}

fn load(tx: &Tx<'_>, canonical_message_id: &str) -> Result<Option<StoredReply>, Error> {
    tx.query_row(LOAD_REPLY, [canonical_message_id], StoredRow::read)
        .optional()
        .map_err(Error::sql("read staged question reply"))?
        .map(StoredRow::into_stored)
        .transpose()
}

fn bind_thread(tx: &Tx<'_>, stored: &StoredReply) -> Result<(), Error> {
    let reply = &stored.reply;
    let session_id = reply.active_session_id();
    if session_id.is_empty() || reply.thread_id.is_empty() {
        return Ok(());
    }
    let binding = ThreadBinding {
        room_id: reply.room_id.clone(),
        user_id: reply.user_id.clone(),
        thread_id: reply.thread_id.clone(),
        session_id: session_id.to_owned(),
    };
    bind_reply_thread(tx, &binding).map_err(Error::Binding)
}

fn reserve(tx: &Tx<'_>, stored: &StoredReply, used_date: &str) -> Result<(), Error> {
    let tokens = stored
        .reply
        .content
        .answer()
        .map_or(Some(0), |answer| answer.tokens.billable())
        .and_then(|tokens| i64::try_from(tokens).ok())
        .ok_or(Error::Corrupt("token count overflow"))?;
    if tokens == 0 || stored.state.is_terminal() {
        return Ok(());
    }
    let reply = &stored.reply;
    tx.execute(
        RESERVE_USAGE,
        params![
            reply.canonical_message_id,
            reply.user_id,
            used_date,
            tokens,
            tx.now_ms()
        ],
    )
    .map(drop)
    .map_err(Error::sql("reserve staged AI usage"))
}

fn mark_delivered(tx: &Tx<'_>, id: &str) -> Result<(), Error> {
    let delivered: Option<[i64; 3]> = tx
        .query_row(MARK_REPLY_DELIVERED, params![id, tx.now_ms()], |row| {
            Ok([row.get(0)?, row.get(1)?, row.get(2)?])
        })
        .optional()
        .map_err(Error::sql("mark question reply delivered"))?;
    let Some([total, input, output]) = delivered else {
        return Err(refused(tx, "mark delivered", id));
    };
    let tokens = Tokens::from_columns([input, output, total, 0, 0])?
        .billable()
        .ok_or(Error::Corrupt("token count overflow"))?;
    if tokens == 0 {
        return Ok(());
    }
    let finalized = tx
        .execute(FINALIZE_STAGED_USAGE, [id])
        .map_err(Error::sql("finalize staged AI usage"))?;
    if finalized != 1 {
        return Err(Error::ReservationMissing);
    }
    Ok(())
}

fn refused(tx: &Tx<'_>, action: &'static str, id: &str) -> Error {
    match load(tx, id) {
        Ok(stored) => Error::Transition {
            action,
            state: stored.map(|stored| stored.state),
        },
        Err(error) => error,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionSettlement {
    Delivered,
    Blocked,
    Cleared,
}

impl QuestionSettlement {
    fn apply(self, tx: &Tx<'_>, id: &str) -> Result<(), Error> {
        let (statement, action) = match self {
            Self::Delivered => return mark_delivered(tx, id),
            Self::Blocked => (BLOCK_REPLY, "block"),
            Self::Cleared => (CLEAR_REPLY, "finalize"),
        };
        let changed = tx
            .execute(statement, params![id, tx.now_ms()])
            .map_err(Error::sql(action))?;
        if changed != 1 {
            return Err(refused(tx, action, id));
        }
        Ok(())
    }
}

pub fn begin_session_deletion(tx: &Tx<'_>, session_id: &str) -> Result<(), Error> {
    let changed = tx
        .execute(PREPARE_SESSION_DELETION, params![session_id, tx.now_ms()])
        .map_err(Error::sql("write session deletion tombstone"))?;
    (changed == 1).then_some(()).ok_or(Error::TombstoneMissing)
}

pub fn complete_session_deletion(tx: &Tx<'_>, session_id: &str) -> Result<(), Error> {
    let committed = tx
        .execute(COMMIT_SESSION_DELETION, params![session_id, tx.now_ms()])
        .map_err(Error::sql("commit session deletion tombstone"))?;
    if committed != 1 {
        return Err(Error::TombstoneMissing);
    }
    tx.execute(CANCEL_SESSION_REPLIES, params![session_id, tx.now_ms()])
        .map(drop)
        .map_err(Error::sql("cancel session replies"))
}

pub fn session_reply_allowed(connection: &Connection, session_id: &str) -> Result<(), Error> {
    let state: Option<String> = connection
        .query_row(DELETION_STATE, [session_id], |row| row.get(0))
        .optional()
        .map_err(Error::sql("read question reply session deletion"))?;
    match state.as_deref() {
        Some(DELETING) => Err(Error::SessionDeletionInProgress),
        Some(DELETED) => Err(Error::SessionDeleted),
        _ => Ok(()),
    }
}
