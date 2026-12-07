use std::time::SystemTime;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use sqlitedb::rusqlite::{OptionalExtension, Row, params};
use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::ledger::{expire_draw, refund_usage, reserve_usage};
use super::queries::{
    CHECK_DRAW, INSERT_DRAW, READ_DRAW, RECLAIM_DRAW, SET_DRAW_REMAINING, TRANSITION_DRAW,
};
use super::{
    DrawOperation, DrawOutcome, DrawRequest, DrawState, Enforcer, Error, date_only, kst_today,
};
use crate::platform::workerbudget::QUOTA_RELEASE_TIMEOUT;
use crate::storage::statedb::{Tx, duration_ms, unix_ms};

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
        let (message_id, token) = (operation.message_id.clone(), operation.claim_token.clone());
        let now = unix_ms(SystemTime::now());
        let valid: bool = self
            .db
            .read(move |connection| {
                connection
                    .query_row(CHECK_DRAW, params![message_id, token, now], |row| {
                        row.get(0)
                    })
                    .map_err(Error::sql("check draw operation claim"))
            })
            .await?;
        if valid { Ok(()) } else { Err(Error::ClaimLost) }
    }

    async fn transition(
        &self,
        operation: &DrawOperation,
        state: DrawState,
        options: WriteOptions,
    ) -> Result<(), Error> {
        let (message_id, token) = (operation.message_id.clone(), operation.claim_token.clone());
        let applied = self
            .db
            .write(options, move |tx| {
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

fn reserve(tx: &Tx<'_>, plan: &Plan) -> Result<DrawOperation, Error> {
    let request = &plan.request;
    let token = claim_token()?;
    let now = tx.now_ms();
    let inserted = tx
        .execute(
            INSERT_DRAW,
            params![
                request.message_id,
                request
                    .room_id
                    .as_ref()
                    .map_or("", crate::bot::types::RoomId::as_str),
                request
                    .user_id
                    .as_ref()
                    .map_or("", crate::bot::types::UserId::as_str),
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
        .map_err(Error::sql("insert draw operation"))?;
    let mut operation = DrawOperation {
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
    if operation.new && !uncharged {
        charge(tx, plan, &mut operation)?;
    }
    Ok(operation)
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
        .map_or("", crate::bot::types::UserId::as_str);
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
