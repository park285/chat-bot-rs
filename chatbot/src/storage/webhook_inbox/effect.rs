use std::fmt;
use std::sync::Arc;

use sqlitedb::rusqlite::{self, Connection, OptionalExtension, params};
use sqlitedb::{Priority, WriteOptions};
use tokio::time::Instant;

use super::queries::{CHANGE_COMMAND_EFFECT, SELECT_STALE_CLAIM};
use super::store::{ClaimRef, fenced};
use super::{Error, Item, Repository, SCOPE};
use crate::storage::statedb::{StateDb, Tx};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandEffect {
    Generation,
    Grounding,
    Answer,
    LongText,
    Image,
    Summary,
}

impl CommandEffect {
    const fn name(self) -> &'static str {
        match self {
            Self::Generation => "generation",
            Self::Grounding => "grounding",
            Self::Answer => "answer",
            Self::LongText => "long_text",
            Self::Image => "image",
            Self::Summary => "summary",
        }
    }
}

pub struct EffectClaim {
    db: Arc<StateDb>,
    claim: ClaimRef,
}

impl PartialEq for EffectClaim {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.db, &other.db) && self.claim == other.claim
    }
}

impl Eq for EffectClaim {}

impl fmt::Debug for EffectClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EffectClaim")
            .field("id", &self.claim.id)
            .finish_non_exhaustive()
    }
}

impl Repository {
    pub(crate) fn effect_claim(&self, item: &Item) -> Arc<EffectClaim> {
        Arc::new(EffectClaim {
            db: Arc::clone(&self.db),
            claim: ClaimRef::of(item),
        })
    }
}

impl EffectClaim {
    pub(crate) fn current_id(
        &self,
        db: &Connection,
        message_id: &str,
        now_ms: i64,
    ) -> rusqlite::Result<Option<i64>> {
        if self.claim.message_id != message_id.trim() {
            return Ok(None);
        }
        db.prepare_cached(SELECT_STALE_CLAIM)?
            .query_row(
                params![
                    SCOPE,
                    self.claim.id,
                    self.claim.message_id,
                    self.claim.token,
                    now_ms
                ],
                |row| row.get(0),
            )
            .optional()
    }

    pub(crate) async fn check(self: &Arc<Self>, message_id: &str) -> Result<(), Error> {
        if self.claim.message_id != message_id.trim() {
            return Err(Error::MissingIdentity);
        }
        let claim = Arc::clone(self);
        self.db
            .read(move |db| {
                let now = crate::storage::statedb::unix_ms(std::time::SystemTime::now());
                claim
                    .current_id(db, &claim.claim.message_id, now)
                    .map_err(Error::sql("check inbox claim before reply"))?
                    .ok_or(Error::ClaimLost)?;
                Ok(())
            })
            .await
    }

    pub(crate) fn begin_grounding(&self, tx: &Tx<'_>) -> Result<(), Error> {
        self.claim
            .change(tx, Some(CommandEffect::Grounding.name()), None)
    }

    pub(crate) async fn begin(
        &self,
        id: &str,
        effect: CommandEffect,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        if self.claim.message_id != id.trim() {
            return Err(Error::MissingIdentity);
        }
        self.change(Some(effect.name()), None, deadline).await
    }

    pub(crate) async fn not_sent(&self, effect: CommandEffect) -> Result<(), Error> {
        self.change(None, Some(effect), None).await
    }

    pub(crate) async fn provider_rejected(&self, deadline: Option<Instant>) -> Result<(), Error> {
        self.change(Some("provider_rejected"), None, deadline).await
    }

    pub(crate) async fn confirm_image(&self) -> Result<(), Error> {
        self.change(Some("image_delivered"), Some(CommandEffect::Image), None)
            .await
    }

    async fn change(
        &self,
        next: Option<&'static str>,
        expected: Option<CommandEffect>,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        let claim = self.claim.clone();
        let options = WriteOptions {
            priority: Priority::High,
            deadline,
        };
        self.db
            .write(options, move |tx| claim.change(tx, next, expected))
            .await
            .map_err(Error::from_write)
    }
}

impl ClaimRef {
    fn change(
        &self,
        tx: &Tx<'_>,
        next: Option<&'static str>,
        expected: Option<CommandEffect>,
    ) -> Result<(), Error> {
        let affected = tx
            .execute(
                CHANGE_COMMAND_EFFECT,
                params![
                    SCOPE,
                    self.id,
                    self.message_id,
                    self.token,
                    tx.now_ms(),
                    next,
                    expected.map(CommandEffect::name)
                ],
            )
            .map_err(Error::sql("change command effect"))?;
        fenced(affected)
    }
}
