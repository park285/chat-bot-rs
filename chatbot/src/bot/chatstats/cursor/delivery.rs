use std::sync::Arc;

use sqlitedb::rusqlite::{self, params};
use tokio::time::Instant;

use super::{CursorError, CursorUpdate, Scope, SummaryCursors, owned_key, write_options};
use crate::bot::irisreply::client_request_id;
use crate::bot::types::MessageContext;
use crate::storage::webhook_inbox::EffectClaim;

const READ: &str = include_str!("../queries/read_deliveries.sql");
const PREPARE: &str = include_str!("../queries/prepare_delivery.sql");
const RECORD: &str = include_str!("../queries/record_receipt.sql");
const SENDING: &str = include_str!("../queries/sending_range.sql");

#[derive(Clone)]
pub(in crate::bot::chatstats) struct Delivery {
    pub id: String,
    request_id: String,
    claim: Option<Arc<EffectClaim>>,
}

impl Delivery {
    pub fn for_summary(meta: &MessageContext) -> Option<Self> {
        Some(Self {
            id: meta.canonical_message_id.trim().to_owned(),
            request_id: client_request_id(meta, "summary", 0)?,
            claim: meta.inbox_claim.clone(),
        })
    }
}

pub(in crate::bot::chatstats) struct PendingDelivery {
    pub delivery: Delivery,
    pub update: CursorUpdate,
    pub revision: i64,
}

pub(in crate::bot::chatstats) enum Resume {
    New,
    Complete,
    Unknown,
    Rejected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::bot::chatstats) enum Receipt {
    Confirmed,
    Rejected,
}

impl Receipt {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Rejected => "rejected",
        }
    }
}

const fn changed(count: usize) -> rusqlite::Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(rusqlite::Error::StatementChangedRows(count))
    }
}

impl SummaryCursors {
    pub(in crate::bot::chatstats) async fn resume(
        &self,
        delivery: &Delivery,
        scope: &Scope,
        deadline: Instant,
    ) -> Result<Resume, CursorError> {
        let key = owned_key(scope);
        let lookup = delivery.clone();
        let receipts = self
            .db
            .read(move |db| {
                let mut query = db.prepare_cached(READ).map_err(CursorError::Select)?;
                let rows = query
                    .query_map(
                        params![lookup.id, key.0, key.1, key.2, lookup.request_id],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, bool>(2)?,
                            ))
                        },
                    )
                    .map_err(CursorError::Select)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(CursorError::Select)
            })
            .await?;
        let mut resume = Resume::New;
        for (id, state, matching) in receipts {
            if !matching || state == "sending" {
                return Ok(Resume::Unknown);
            }
            if state == "repair_rejection" {
                self.record(&id, Receipt::Rejected, deadline).await?;
            }
            if state == "rejected" || state == "repair_rejection" && id == delivery.id {
                return Ok(Resume::Rejected);
            }
            if state == "confirmed" {
                self.apply(&id, deadline).await?;
            }
            if id == delivery.id {
                resume = Resume::Complete;
            }
        }
        Ok(resume)
    }

    pub(in crate::bot::chatstats) async fn sending_range(
        &self,
        scope: &Scope,
        revision: i64,
        cursor: i64,
    ) -> Result<bool, CursorError> {
        let key = owned_key(scope);
        self.db
            .read(move |db| {
                db.query_row(
                    SENDING,
                    params![key.0, key.1, key.2, revision, cursor],
                    |row| row.get(0),
                )
                .map_err(CursorError::Select)
            })
            .await
    }

    pub(in crate::bot::chatstats) async fn prepare(
        &self,
        pending: PendingDelivery,
        deadline: Instant,
    ) -> Result<Delivery, CursorError> {
        let PendingDelivery {
            delivery,
            update,
            revision,
        } = pending;
        let key = owned_key(&update.scope);
        self.db
            .write(write_options(deadline), move |tx| {
                let inbox_id = match &delivery.claim {
                    Some(claim) => Some(
                        claim
                            .current_id(tx, &delivery.id, tx.now_ms())?
                            .ok_or(rusqlite::Error::QueryReturnedNoRows)?,
                    ),
                    None => None,
                };
                changed(tx.execute(
                    PREPARE,
                    params![
                        delivery.id,
                        delivery.request_id,
                        key.0,
                        key.1,
                        key.2,
                        update.cursor,
                        revision,
                        update.kind.as_str(),
                        tx.now_ms(),
                        inbox_id,
                    ],
                )?)?;
                Ok(delivery)
            })
            .await
            .map_err(CursorError::Delivery)
    }

    pub(in crate::bot::chatstats) async fn record(
        &self,
        id: &str,
        receipt: Receipt,
        deadline: Instant,
    ) -> Result<(), CursorError> {
        let id = id.to_owned();
        self.db
            .write(write_options(deadline), move |tx| {
                changed(tx.execute(RECORD, params![id, tx.now_ms(), receipt.as_str()])?)
            })
            .await
            .map_err(CursorError::Delivery)
    }

    pub(in crate::bot::chatstats) async fn apply(
        &self,
        id: &str,
        deadline: Instant,
    ) -> Result<(), CursorError> {
        let id = id.to_owned();
        self.db
            .write(write_options(deadline), move |tx| {
                crate::storage::delivery::apply_summary(tx, &id)
            })
            .await
            .map_err(CursorError::Delivery)
    }
}
