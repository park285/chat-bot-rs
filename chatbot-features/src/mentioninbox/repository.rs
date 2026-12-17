mod prune;
mod rows;
mod transition;

pub(super) use transition::{expire_claim, replay_cutoff_ms};

use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{OptionalExtension, params};

use super::delivery::ClaimLocks;
use super::error::{Error, Invalid, Permanent};
use super::identity::markdown_sha256;
use super::queries::{
    LOAD_ACTIVE_CLAIM, LOAD_CLAIM, LOAD_CLAIM_ITEMS, PREPARE_CLAIM, RECORD_DELIVERY_START,
};
use super::{Claim, ClaimState, Item, MAX_CLAIM_ITEMS, MAX_MARKDOWN_CHARS, RepositoryMetrics};

pub use prune::PruneSettings;
use rows::{claim_row, item_row};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Digest {
    pub markdown_body: String,
    pub body_sha256: String,
    pub rich_text: bool,
}

impl Digest {
    fn validated(self) -> Result<Self, Error> {
        let markdown_body = self.markdown_body.trim();
        if markdown_body.is_empty() {
            return Err(Error::Invalid(Invalid::EmptyBody));
        }
        if markdown_body.chars().count() > MAX_MARKDOWN_CHARS {
            return Err(Error::Invalid(Invalid::BodyTooLong));
        }
        let expected = markdown_sha256(markdown_body);
        let provided = self.body_sha256.trim();
        if !provided.is_empty() && provided != expected {
            return Err(Error::Invalid(Invalid::BodyHashMismatch));
        }
        Ok(Self {
            markdown_body: markdown_body.to_owned(),
            body_sha256: expected,
            rich_text: self.rich_text,
        })
    }
}

#[derive(Clone)]
pub struct StateRepository {
    pub(super) locks: ClaimLocks,
    db: Arc<StateDb>,
    metrics: Arc<dyn RepositoryMetrics>,
}

fn claim_key(claim_id: &str) -> Result<String, Error> {
    let claim_id = claim_id.trim();
    if claim_id.is_empty() {
        Err(Error::ClaimNotFound)
    } else {
        Ok(claim_id.to_owned())
    }
}

impl StateRepository {
    pub fn new(db: Arc<StateDb>, metrics: Arc<dyn RepositoryMetrics>) -> Self {
        Self {
            db,
            metrics,
            locks: ClaimLocks::default(),
        }
    }

    pub fn admission_recorder(
        &self,
        policy: &super::Policy,
        metrics: Arc<dyn super::AdmissionMetrics>,
    ) -> Result<super::AdmissionRecorder, Error> {
        let mut recorder = super::AdmissionRecorder::new(policy, metrics)?;
        recorder.locks = self.locks.clone();
        Ok(recorder)
    }

    async fn write<T, F>(&self, apply: F) -> Result<T, Error>
    where
        F: FnOnce(&Tx<'_>) -> Result<T, Error> + Send + 'static,
        T: Send + 'static,
    {
        self.db
            .write(WriteOptions::default(), apply)
            .await
            .map_err(Error::from_write)
    }

    pub async fn load_active_claim(
        &self,
        room_id: &str,
        target_user_id: &str,
    ) -> Result<Option<Claim>, Error> {
        let (room_id, target_user_id) =
            (room_id.trim().to_owned(), target_user_id.trim().to_owned());
        self.db
            .read(move |connection| {
                connection
                    .query_row(
                        LOAD_ACTIVE_CLAIM,
                        params![room_id, target_user_id],
                        claim_row,
                    )
                    .optional()
                    .map_err(Error::sql("load active mention digest claim"))
            })
            .await
    }

    pub async fn list_claim_items(&self, claim_id: &str) -> Result<Vec<Item>, Error> {
        let claim_id = claim_key(claim_id)?;
        self.db
            .read(move |connection| {
                let mut statement = connection
                    .prepare_cached(LOAD_CLAIM_ITEMS)
                    .map_err(Error::sql("load mention digest claim items"))?;
                statement
                    .query_map([claim_id], item_row)
                    .map_err(Error::sql("load mention digest claim items"))?
                    .take(MAX_CLAIM_ITEMS + 1)
                    .collect::<Result<_, _>>()
                    .map_err(Error::sql("scan mention digest claim item"))
            })
            .await
    }

    pub async fn prepare_claim(&self, claim_id: &str, digest: Digest) -> Result<Claim, Error> {
        let claim_id = claim_key(claim_id)?;
        let digest = digest.validated()?;
        self.write(move |tx| prepare_or_load(tx, &claim_id, &digest))
            .await
    }

    pub async fn record_delivery_start(
        &self,
        claim_id: &str,
        started_at: SystemTime,
    ) -> Result<bool, Error> {
        let claim_id = claim_key(claim_id)?;
        let started_ms = unix_ms(started_at);
        self.write(move |tx| {
            tx.execute(RECORD_DELIVERY_START, params![claim_id, started_ms])
                .map(|recorded| recorded == 1)
                .map_err(Error::sql("record mention digest delivery start"))
        })
        .await
    }
}

fn prepare_or_load(tx: &Tx<'_>, claim_id: &str, digest: &Digest) -> Result<Claim, Error> {
    let prepared = tx
        .query_row(
            PREPARE_CLAIM,
            params![
                claim_id,
                digest.markdown_body,
                digest.body_sha256,
                tx.now_ms(),
                digest.rich_text
            ],
            claim_row,
        )
        .optional()
        .map_err(Error::sql("prepare mention digest claim"))?;
    if let Some(claim) = prepared {
        return Ok(claim);
    }
    let stored = tx
        .query_row(LOAD_CLAIM, [claim_id], claim_row)
        .optional()
        .map_err(Error::sql("load mention digest claim"))?
        .ok_or(Error::ClaimNotFound)?;
    if !matches!(stored.state, ClaimState::Ready | ClaimState::Delivered) {
        return Err(Error::ClaimNotReady);
    }
    if stored.markdown_body.trim().is_empty()
        || stored.body_sha256 != markdown_sha256(&stored.markdown_body)
    {
        return Err(Error::Permanent(Permanent::StoredBodyIntegrity));
    }
    Ok(stored)
}
