use std::time::SystemTime;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use chatbot_platform::workerbudget::QUOTA_RELEASE_TIMEOUT;
use chatbot_state::storage::statedb::{Tx, duration_ms, unix_ms};
use chatbot_state::storage::webhook_inbox::EffectClaim;
use sqlitedb::rusqlite::{OptionalExtension, Row, params};
use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::ledger::{expire_draw, refund_usage, reserve_usage};
use super::queries::{
    CHECK_DRAW, CHECK_DRAW_SESSION, CHECK_DRAW_TARGET, DRAW_SESSION, INSERT_DRAW, READ_DRAW,
    RECLAIM_DRAW, SET_DRAW_REMAINING, TRANSITION_DRAW,
};
use super::{
    DrawOperation, DrawOutcome, DrawRequest, DrawState, Enforcer, Error, date_only, kst_today,
};
use crate::types::MessageContext;
use sqlitedb::rusqlite::Connection;

const TOKEN_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const TOKEN_LEN: usize = 26;
const UNCHARGED_REMAINING: i64 = -1;

struct Plan {
    request: DrawRequest,
    date: String,
    limit: i64,
    exempt: bool,
}

struct StoredDraw {
    room_id: String,
    user_id: String,
    session_id: String,
    thread_id: String,
    thread_scope: i64,
    charged: bool,
    claim_token: String,
    state: DrawState,
    remaining: i64,
}

impl StoredDraw {
    fn from_row(row: &Row<'_>) -> sqlitedb::rusqlite::Result<Self> {
        Ok(Self {
            room_id: row.get(0)?,
            user_id: row.get(1)?,
            session_id: row.get(2)?,
            thread_id: row.get(3)?,
            thread_scope: row.get(4)?,
            charged: row.get(5)?,
            claim_token: row.get(6)?,
            state: row.get(7)?,
            remaining: row.get(8)?,
        })
    }

    fn same_target(&self, request: &DrawRequest) -> bool {
        self.session_id == request.session_id
            && self.thread_id == request.thread_id_str()
            && self.thread_scope == request.thread_scope
    }
}

impl Enforcer {
    pub async fn reserve_draw(
        &self,
        request: DrawRequest,
        deadline: Option<Instant>,
    ) -> Result<DrawOperation, Error> {
        if request.message_id.trim().is_empty()
            || request.room_id.is_none()
            || request.user_id.is_none()
            || request.lease.is_zero()
        {
            return Err(Error::MissingIdentity);
        }
        let plan = Plan {
            exempt: request.exempt || self.limit <= 0,
            date: date_only(kst_today((self.clock)())),
            limit: self.limit,
            request,
        };
        let options = WriteOptions {
            deadline,
            ..WriteOptions::default()
        };
        self.db
            .write(options, move |tx| reserve(tx, &plan))
            .await
            .map_err(Error::from_write)
    }

    pub async fn begin_grounding(
        &self,
        operation: &DrawOperation,
        deadline: Instant,
    ) -> Result<(), Error> {
        let operation = operation.clone();
        let options = WriteOptions {
            deadline: Some(deadline),
            priority: Priority::High,
        };
        self.db
            .write(options, move |tx| {
                operation.require_state(tx, DrawState::Reserved, tx.now_ms())?;
                if let Some(claim) = &operation.inbox_claim {
                    claim.begin_grounding(tx).map_err(Error::Grounding)?;
                }
                Ok(())
            })
            .await
            .map_err(Error::from_write)
    }

    pub async fn start_draw(
        &self,
        operation: &DrawOperation,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        let options = WriteOptions {
            deadline,
            ..WriteOptions::default()
        };
        self.transition(operation, DrawState::ProviderStarted, options)
            .await
    }

    pub async fn finish_draw(
        &self,
        operation: &DrawOperation,
        outcome: DrawOutcome,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        let settle = Instant::now() + QUOTA_RELEASE_TIMEOUT;
        let options = WriteOptions {
            priority: Priority::High,
            deadline: Some(deadline.map_or(settle, |deadline| deadline.min(settle))),
        };
        self.transition(operation, outcome.state(), options).await
    }

    pub async fn check_draw(&self, operation: &DrawOperation) -> Result<(), Error> {
        let operation = operation.clone();
        self.db
            .read(move |connection| {
                operation.require_state(
                    connection,
                    DrawState::ProviderStarted,
                    unix_ms(SystemTime::now()),
                )
            })
            .await
    }

    async fn transition(
        &self,
        operation: &DrawOperation,
        state: DrawState,
        options: WriteOptions,
    ) -> Result<(), Error> {
        let (message_id, token) = (operation.message_id.clone(), operation.claim_token.clone());
        let inbox_claim = operation.inbox_claim.clone();
        let applied = self
            .db
            .write(options, move |tx| {
                if state == DrawState::ProviderStarted {
                    require_owner(tx, inbox_claim.as_deref(), &message_id, tx.now_ms())?;
                }
                transition(tx, &message_id, &token, state)
            })
            .await
            .map_err(Error::from_write)?;
        if applied {
            Ok(())
        } else {
            Err(Error::ClaimLost)
        }
    }
}

fn require_owner(
    db: &Connection,
    claim: Option<&EffectClaim>,
    id: &str,
    now: i64,
) -> Result<(), Error> {
    if let Some(claim) = claim
        && claim
            .current_id(db, id, now)
            .map_err(Error::sql("check inbox claim for draw"))?
            .is_none()
    {
        return Err(Error::ClaimLost);
    }
    Ok(())
}

fn reserve(tx: &Tx<'_>, plan: &Plan) -> Result<DrawOperation, Error> {
    let request = &plan.request;
    require_owner(
        tx,
        request.inbox_claim.as_deref(),
        &request.message_id,
        tx.now_ms(),
    )?;
    let token = claim_token()?;
    let inserted = insert_reservation(tx, plan, &token)?;
    let mut operation = DrawOperation {
        inbox_claim: request.inbox_claim.clone(),
        message_id: request.message_id.clone(),
        claim_token: token,
        state: DrawState::Reserved,
        remaining: None,
        new: inserted == 1,
    };
    let uncharged = if operation.new {
        plan.exempt
    } else {
        replay(tx, plan, &mut operation)?
    };
    if operation.new {
        validate_target(tx, request)?;
        if !uncharged {
            charge(tx, plan, &mut operation)?;
        }
    }
    Ok(operation)
}

fn insert_reservation(tx: &Tx<'_>, plan: &Plan, token: &str) -> Result<usize, Error> {
    let request = &plan.request;
    let now = tx.now_ms();
    tx.execute(
        INSERT_DRAW,
        params![
            request.message_id,
            request
                .room_id
                .as_ref()
                .ok_or(Error::MissingIdentity)?
                .as_str(),
            request
                .user_id
                .as_ref()
                .ok_or(Error::MissingIdentity)?
                .as_str(),
            request.session_id,
            request.thread_id_str(),
            request.thread_scope,
            plan.date,
            !plan.exempt,
            token,
            now + duration_ms(request.lease),
            now
        ],
    )
    .map_err(Error::sql("insert draw operation"))
}

fn validate_target(tx: &Tx<'_>, request: &DrawRequest) -> Result<(), Error> {
    let room = request.room_id.as_ref().ok_or(Error::MissingIdentity)?;
    let user = request.user_id.as_ref().ok_or(Error::MissingIdentity)?;
    let allowed: bool = tx
        .query_row(
            CHECK_DRAW_TARGET,
            params![
                request.session_id,
                room.as_str(),
                user.as_str(),
                request.requires_existing
            ],
            |row| row.get(0),
        )
        .map_err(Error::sql("validate draw session before reservation"))?;
    if !allowed {
        return Err(Error::TargetChanged);
    }
    let Some(thread) = &request.session_thread else {
        return Ok(());
    };
    let owner = chatbot_state::session::SessionOwner::new(room.as_str(), user.as_str());
    match chatbot_state::session::resolve_thread(tx, owner, thread, tx.now_ms()) {
        Ok(resolved) if resolved.metadata.session_id == request.session_id => Ok(()),
        Err(chatbot_state::session::SessionError::MetadataNotFound)
            if !request.requires_existing =>
        {
            Ok(())
        }
        Ok(_) | Err(chatbot_state::session::SessionError::MetadataNotFound) => {
            Err(Error::TargetChanged)
        }
        Err(error) => Err(Error::Session(error)),
    }
}

fn replay(tx: &Tx<'_>, plan: &Plan, operation: &mut DrawOperation) -> Result<bool, Error> {
    let request = &plan.request;
    expire_draw(tx, &operation.message_id)?;
    let stored = tx
        .query_row(READ_DRAW, [&operation.message_id], StoredDraw::from_row)
        .map_err(Error::sql("read draw operation"))?;
    if request
        .room_id
        .as_ref()
        .is_none_or(|room_id| stored.room_id != room_id.as_str())
        || request
            .user_id
            .as_ref()
            .is_none_or(|user_id| stored.user_id != user_id.as_str())
    {
        return Err(Error::OwnerMismatch);
    }
    operation.state = stored.state;
    operation.remaining = remaining(stored.remaining);
    if stored.state != DrawState::Released {
        operation.claim_token = stored.claim_token;
        return Ok(!stored.charged);
    }
    if !stored.same_target(request) {
        return Err(Error::TargetChanged);
    }
    tx.execute(
        RECLAIM_DRAW,
        params![
            operation.message_id,
            operation.claim_token,
            plan.date,
            duration_ms(request.lease),
            tx.now_ms()
        ],
    )
    .map_err(Error::sql("reclaim unattempted draw"))?;
    operation.new = true;
    operation.state = DrawState::Reserved;
    operation.remaining = None;
    Ok(!stored.charged)
}

fn charge(tx: &Tx<'_>, plan: &Plan, operation: &mut DrawOperation) -> Result<(), Error> {
    let user_id = plan
        .request
        .user_id
        .as_ref()
        .map_or("", crate::types::UserId::as_str);
    let reserved = reserve_usage(tx, user_id, &plan.date, plan.limit)?;
    if !reserved.allowed {
        return Err(Error::Exceeded {
            used: reserved.used,
            limit: plan.limit,
        });
    }
    let remaining = plan.limit - reserved.used;
    operation.remaining = Some(remaining);
    tx.execute(SET_DRAW_REMAINING, params![operation.message_id, remaining])
        .map(drop)
        .map_err(Error::sql("save draw reservation"))
}

type Transitioned = (String, String, bool, DrawState);

fn transition(tx: &Tx<'_>, message_id: &str, token: &str, state: DrawState) -> Result<bool, Error> {
    let transitioned: Option<Transitioned> = tx
        .query_row(
            TRANSITION_DRAW,
            params![message_id, token, state.as_str(), tx.now_ms()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(Error::sql("update draw operation"))?;
    let Some((user_id, date, charged, landed)) = transitioned else {
        return Ok(false);
    };
    if landed == DrawState::Released && charged {
        refund_usage(tx, &user_id, &date, 1)?;
    }
    Ok(true)
}

const fn remaining(stored: i64) -> Option<i64> {
    if stored == UNCHARGED_REMAINING {
        None
    } else {
        Some(stored)
    }
}

fn claim_token() -> Result<String, Error> {
    let mut bytes = [0_u8; TOKEN_LEN];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::Token)?;
    Ok(bytes
        .iter()
        .map(|byte| char::from(TOKEN_ALPHABET[usize::from(byte % 32)]))
        .collect())
}

pub fn reserved_session(
    connection: &Connection,
    message_id: &str,
    room: &str,
    user: &str,
) -> Result<Option<String>, Error> {
    connection
        .query_row(DRAW_SESSION, params![message_id, room, user], |row| {
            row.get(0)
        })
        .optional()
        .map_err(Error::sql("read reserved draw session"))
}

impl DrawOperation {
    fn require_state(&self, db: &Connection, state: DrawState, now: i64) -> Result<(), Error> {
        require_owner(db, self.inbox_claim.as_deref(), &self.message_id, now)?;
        let valid: bool = db
            .prepare_cached(CHECK_DRAW)
            .and_then(|mut query| {
                query.query_row(
                    params![self.message_id, self.claim_token, now, state.as_str()],
                    |row| row.get(0),
                )
            })
            .map_err(Error::sql("check draw operation claim"))?;
        if valid { Ok(()) } else { Err(Error::ClaimLost) }
    }

    pub fn owns_session(&self, tx: &Tx<'_>, context: &MessageContext) -> Result<bool, Error> {
        if self.message_id != context.canonical_message_id {
            return Ok(false);
        }
        tx.query_row(
            CHECK_DRAW_SESSION,
            params![
                self.message_id,
                self.claim_token,
                tx.now_ms(),
                context.room_id,
                context.user_id,
                context.active_session_id
            ],
            |row| row.get(0),
        )
        .map_err(Error::sql("check draw session ownership"))
    }
}
