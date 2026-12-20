use std::sync::Arc;

use chatbot_features::irisreply::client_request_id;
use chatbot_features::types::MessageContext;
use chatbot_state::storage::statedb::Tx;
use chatbot_state::storage::webhook_inbox::EffectClaim;
use sqlitedb::rusqlite::{self, params};
use tokio::time::Instant;

use super::{CursorError, CursorUpdate, Scope, SummaryCursors, owned_key, write_options};
use crate::chatstats::SelectedMessages;

const READ: &str = include_str!("../queries/read_deliveries.sql");
const PREPARE: &str = include_str!("../queries/prepare_delivery.sql");
const RECORD: &str = include_str!("../queries/record_receipt.sql");
const SENDING: &str = include_str!("../queries/sending_range.sql");

#[derive(Clone)]
pub(in crate::chatstats) struct Delivery {
    pub id: String,
    request_id: String,
    claim: Option<Arc<EffectClaim>>,
}

impl Delivery {
    fn current_inbox_id(&self, tx: &Tx<'_>) -> rusqlite::Result<Option<i64>> {
        self.claim
            .as_ref()
            .map(|claim| {
                claim
                    .current_id(tx, &self.id, tx.now_ms())?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)
            })
            .transpose()
    }

    pub fn for_summary(meta: &MessageContext) -> Option<Self> {
        Some(Self {
            id: meta.canonical_message_id.trim().to_owned(),
            request_id: client_request_id(meta, "summary", 0)?,
            claim: meta.inbox_claim.clone(),
        })
    }
}

pub(in crate::chatstats) struct PendingDelivery {
    pub delivery: Delivery,
    pub update: CursorUpdate,
    pub revision: i64,
}

pub(in crate::chatstats) enum Resume {
    New,
    Complete,
    Unknown,
    Rejected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::chatstats) enum Receipt {
    Confirmed,
    Rejected,
}

pub(in crate::chatstats) enum DeliveryChange {
    Record(String, Receipt),
    Apply(String),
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
    pub(in crate::chatstats) async fn resume(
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
                self.settle(
                    delivery,
                    DeliveryChange::Record(id.clone(), Receipt::Rejected),
                    deadline,
                )
                .await?;
            }
            if state == "rejected" || state == "repair_rejection" && id == delivery.id {
                return Ok(Resume::Rejected);
            }
            if state == "confirmed" {
                self.settle(delivery, DeliveryChange::Apply(id.clone()), deadline)
                    .await?;
            }
            if id == delivery.id {
                resume = Resume::Complete;
            }
        }
        Ok(resume)
    }

    pub(in crate::chatstats) async fn sending_range(
        &self,
        scope: &Scope,
        revision: i64,
        selected: &SelectedMessages,
    ) -> Result<bool, CursorError> {
        let key = owned_key(scope);
        let (cursor, rebase) = (selected.cursor(), selected.rebase);
        self.db
            .read(move |db| {
                db.query_row(
                    SENDING,
                    params![key.0, key.1, key.2, revision, cursor, rebase],
                    |row| row.get(0),
                )
                .map_err(CursorError::Select)
            })
            .await
    }

    pub(in crate::chatstats) async fn prepare(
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
                let inbox_id = delivery.current_inbox_id(tx)?;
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

    pub(in crate::chatstats) async fn settle(
        &self,
        owner: &Delivery,
        change: DeliveryChange,
        deadline: Instant,
    ) -> Result<(), CursorError> {
        let owner = owner.clone();
        self.db
            .write(write_options(deadline), move |tx| {
                owner.current_inbox_id(tx)?;
                match change {
                    DeliveryChange::Record(id, receipt) => {
                        changed(tx.execute(RECORD, params![id, tx.now_ms(), receipt.as_str()])?)
                    }
                    DeliveryChange::Apply(id) => {
                        chatbot_state::storage::delivery::apply_summary(tx, &id)
                    }
                }
            })
            .await
            .map_err(CursorError::Delivery)
    }
}
