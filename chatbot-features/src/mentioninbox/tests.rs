mod admission;
mod golden;
mod prune;
mod render;
mod repository;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::Tx;
use chatbot_state::storage::webhook_inbox::AfterCommit;
use chatbot_state::testsupport::TempState;
use iris_client::webhook::{Message, MessageJson, WebhookMention};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::OptionalExtension;

use super::error::Error;
use super::{
    AdmissionMetrics, AdmissionRecorder, ClaimResult, PolicyPhase, PolicyScope, RecordResult,
    RepositoryMetrics, Resolution, StateRepository,
};
use super::{Claim, Digest, Item, Policy};

const ROOM: &str = "100";

type ItemRow = (String, String, Option<String>, Option<String>);

pub(super) fn record_message(
    recorder: &AdmissionRecorder,
    tx: &Tx<'_>,
    message: &Message,
    admitted_at: SystemTime,
) -> Result<AfterCommit, Error> {
    recorder.prepare(message).map_or_else(
        || Ok(Box::new(|| {}) as AfterCommit),
        |input| recorder.record(tx, &input, admitted_at),
    )
}

fn row(target: &str, state: &str, resolution: &str) -> ItemRow {
    (
        target.to_owned(),
        state.to_owned(),
        Some(resolution.to_owned()),
        None,
    )
}

fn digest(body: &str) -> Digest {
    Digest {
        markdown_body: body.to_owned(),
        body_sha256: String::new(),
        rich_text: true,
    }
}
const BASE_SECS: u64 = 1_700_000_000;

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(BASE_SECS + seconds)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Recorded {
    records: Vec<(RecordResult, usize)>,
    resolves: Vec<(Resolution, usize)>,
    claims: Vec<ClaimResult>,
    blocks: Vec<(PolicyPhase, PolicyScope, usize)>,
    pending: Vec<usize>,
}

#[derive(Default)]
struct Metrics(Mutex<Recorded>);

impl Metrics {
    fn take(&self) -> Recorded {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn with(&self, update: impl FnOnce(&mut Recorded)) {
        update(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

impl AdmissionMetrics for Metrics {
    fn observe_mention_inbox_record(&self, result: RecordResult, count: usize) {
        self.with(|recorded| recorded.records.push((result, count)));
    }

    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize) {
        self.with(|recorded| recorded.resolves.push((reason, count)));
    }

    fn observe_mention_digest_claim(&self, result: ClaimResult) {
        self.with(|recorded| recorded.claims.push(result));
    }

    fn observe_mention_inbox_policy_block(
        &self,
        phase: PolicyPhase,
        scope: PolicyScope,
        count: usize,
    ) {
        self.with(|recorded| recorded.blocks.push((phase, scope, count)));
    }
}

impl RepositoryMetrics for Metrics {
    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize) {
        self.with(|recorded| recorded.resolves.push((reason, count)));
    }

    fn set_mention_digest_pending(&self, count: usize) {
        self.with(|recorded| recorded.pending.push(count));
    }
}

fn policy() -> Policy {
    Policy {
        enabled: true,
        recent_window: Duration::from_mins(10),
        retention: Duration::from_hours(24 * 7),
        claim_limit: 50,
        ..Policy::default()
    }
}

fn message(user: &str, chat_log_id: &str, mentions: &[&str]) -> Message {
    Message {
        room: ROOM.to_owned(),
        sender: Some(format!("name-{user}")),
        json: MessageJson {
            user_id: user.to_owned(),
            chat_log_id: chat_log_id.to_owned(),
            mentions: mentions
                .iter()
                .map(|target| WebhookMention {
                    user_id: (*target).to_owned(),
                    ..WebhookMention::default()
                })
                .collect(),
            ..MessageJson::default()
        },
        ..Message::default()
    }
}

struct Fixture {
    state: TempState,
    metrics: Arc<Metrics>,
    recorder: Arc<AdmissionRecorder>,
    repository: StateRepository,
}

impl Fixture {
    async fn open(policy: &Policy) -> Self {
        let state = TempState::open().await;
        let metrics = Arc::new(Metrics::default());
        let repository = StateRepository::new(
            Arc::clone(&state.db),
            Arc::clone(&metrics) as Arc<dyn RepositoryMetrics>,
        );
        let recorder = Arc::new(
            repository
                .admission_recorder(policy, Arc::clone(&metrics) as Arc<dyn AdmissionMetrics>)
                .expect("recorder"),
        );
        Self {
            state,
            metrics,
            recorder,
            repository,
        }
    }

    async fn admit(&self, message: &Message, admitted_at: SystemTime) {
        let (recorder, message) = (Arc::clone(&self.recorder), message.clone());
        let hook = self
            .state
            .db
            .write(WriteOptions::default(), move |tx| {
                record_message(&recorder, tx, &message, admitted_at)
            })
            .await
            .map_err(Error::from_write)
            .expect("record admission");
        hook();
    }

    async fn active_claim(&self, target: &str) -> Claim {
        self.repository
            .load_active_claim(ROOM, target)
            .await
            .expect("load")
            .expect("active claim")
    }

    async fn claim_items(&self, claim_id: &str) -> Vec<Item> {
        self.repository
            .list_claim_items(claim_id)
            .await
            .expect("items")
    }

    async fn prepare(&self, claim_id: &str) {
        self.repository
            .prepare_claim(claim_id, digest("body"))
            .await
            .expect("prepare");
    }

    async fn items(&self) -> Vec<ItemRow> {
        self.state
            .db
            .read(|connection| {
                let mut statement = connection
                    .prepare(
                        "SELECT target_user_id, state, resolution_reason, claim_id \
                         FROM mention_inbox_items ORDER BY id",
                    )
                    .map_err(Error::sql("test items"))?;
                statement
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })
                    .map_err(Error::sql("test items"))?
                    .collect::<Result<_, _>>()
                    .map_err(Error::sql("test items"))
            })
            .await
            .expect("items")
    }

    async fn claim_state(&self, claim_id: &str) -> Option<(String, i64, i64)> {
        let claim_id = claim_id.to_owned();
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(
                        "SELECT state, attempts, remaining_count FROM mention_digest_claims WHERE id = ?1",
                        [claim_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(Error::sql("test claim"))
            })
            .await
            .expect("claim")
    }

    async fn close(self) {
        drop(self.repository);
        drop(self.recorder);
        self.state.close().await;
    }
}
