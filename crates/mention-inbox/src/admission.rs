pub mod input;
mod window;

use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::{Tx, unix_ms};
use chatbot_state::storage::webhook_inbox::{self, AdmissionWrite, AfterCommit, BoxError};
use iris_client::webhook::Message;
use sqlitedb::rusqlite::params;

use super::error::{Error, Invalid};
use super::lock::ClaimLocks;
use super::policy::{Normalized, Policy};
use super::queries::CAPTURE_ITEM;

use super::repository::StateRepository;
use chatbot_platform::mention_digest::{
    AdmissionMetrics, ClaimResult, PolicyPhase, PolicyScope, RecordResult, Resolution,
};
use input::Admission;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Observation {
    stored: usize,
    duplicate: usize,
    skipped: usize,
    recent: usize,
    expired: usize,
    failed: usize,
    policy_room_blocks: usize,
    policy_user_blocks: usize,
    claim: Option<ClaimResult>,
}

impl Observation {
    fn commit_hook(self, metrics: Arc<dyn AdmissionMetrics>) -> AfterCommit {
        Box::new(move || self.report(metrics.as_ref()))
    }

    fn report(self, metrics: &dyn AdmissionMetrics) {
        let records = [
            (RecordResult::Stored, self.stored),
            (RecordResult::Duplicate, self.duplicate),
            (RecordResult::Skipped, self.skipped),
        ];
        let resolutions = [
            (Resolution::RecentReturn, self.recent),
            (Resolution::Expired, self.expired),
            (Resolution::PermanentFailure, self.failed),
        ];
        for (result, count) in records.into_iter().filter(|(_, count)| *count > 0) {
            metrics.observe_mention_inbox_record(result, count);
        }
        for (reason, count) in resolutions.into_iter().filter(|(_, count)| *count > 0) {
            metrics.observe_mention_inbox_resolve(reason, count);
        }
        if let Some(claim) = self.claim {
            metrics.observe_mention_digest_claim(claim);
        }
        let blocks = [
            (PolicyScope::Room, self.policy_room_blocks),
            (PolicyScope::User, self.policy_user_blocks),
        ];
        for (scope, count) in blocks.into_iter().filter(|(_, count)| *count > 0) {
            metrics.observe_mention_inbox_policy_block(PolicyPhase::Admission, scope, count);
        }
    }
}

pub struct AdmissionRecorder {
    locks: ClaimLocks,
    policy: Normalized,
    metrics: Arc<dyn AdmissionMetrics>,
}

impl StateRepository {
    pub fn admission_recorder(
        &self,
        policy: &Policy,
        metrics: Arc<dyn AdmissionMetrics>,
    ) -> Result<AdmissionRecorder, Error> {
        AdmissionRecorder::new(policy, metrics, self.locks.clone())
    }
}
impl AdmissionRecorder {
    pub(super) fn new(
        policy: &Policy,
        metrics: Arc<dyn AdmissionMetrics>,
        locks: ClaimLocks,
    ) -> Result<Self, Error> {
        if policy.retention.is_zero() {
            return Err(Error::Invalid(Invalid::ZeroRetention));
        }
        Ok(Self {
            policy: Normalized::new(policy),
            locks,
            metrics,
        })
    }

    pub(super) fn record(
        &self,
        tx: &Tx<'_>,
        input: &Admission,
        admitted_at: SystemTime,
    ) -> Result<AfterCommit, Error> {
        let mut observation = Observation::default();
        let Some(source_message) = self.admissible(input, &mut observation) else {
            observation.skipped = 1;
            return Ok(observation.commit_hook(Arc::clone(&self.metrics)));
        };
        let capture = Capture {
            locks: &self.locks,
            tx,
            input,
            source_message,
            admitted_ms: unix_ms(admitted_at),
        };
        capture.store_targets(
            self.capture_targets(input, &mut observation),
            &mut observation,
        )?;
        if self.return_blocked_by_policy(input) {
            observation.policy_user_blocks += 1;
        }
        match self.reply_thread(input) {
            Some(reply_thread_id) => {
                let window = ReturnWindow::new(&self.policy, admitted_at);
                window.resolve(&capture, reply_thread_id, &mut observation)?;
            }
            None if observation.stored == 0 && observation.duplicate == 0 => {
                observation.skipped += 1;
            }
            None => {}
        }
        Ok(observation.commit_hook(Arc::clone(&self.metrics)))
    }

    fn admissible<'a>(
        &self,
        input: &'a Admission,
        observation: &mut Observation,
    ) -> Option<&'a str> {
        if self.policy.access.disabled_room(&input.room_id) {
            observation.policy_room_blocks += 1;
        }
        let blocked = !input.valid_route
            || input.is_mine
            || input.room_id.is_empty()
            || observation.policy_room_blocks > 0
            || self.policy.banned_room(&input.room_id)
            || input.sender_user_id.is_empty()
            || self.policy.banned_user(&input.sender_user_id);
        input.source_message.as_deref().filter(|_| !blocked)
    }

    fn return_eligible(&self, input: &Admission) -> bool {
        !self.policy.banned_user(&input.sender_user_id)
            && input.reply_thread_id.is_some()
            && !input.system_profile_event
    }

    fn reply_thread<'a>(&self, input: &'a Admission) -> Option<&'a str> {
        let allowed = self
            .policy
            .access
            .allows(&input.room_id, &input.sender_user_id);
        input
            .reply_thread_id
            .as_deref()
            .filter(|_| allowed && self.return_eligible(input))
    }

    fn return_blocked_by_policy(&self, input: &Admission) -> bool {
        self.policy
            .access
            .blocked_scope(&input.room_id, &input.sender_user_id)
            == Some(PolicyScope::User)
            && self.return_eligible(input)
    }

    fn capture_targets<'a>(
        &self,
        input: &'a Admission,
        observation: &mut Observation,
    ) -> Vec<&'a str> {
        let mut targets: Vec<&str> = Vec::with_capacity(input.mentions.len());
        for target in &input.mentions {
            let user_id = target.user_id.trim();
            if user_id.is_empty()
                || user_id == input.sender_user_id
                || self.policy.banned_user(user_id)
            {
                continue;
            }
            if self.policy.access.blocked_scope(&input.room_id, user_id) == Some(PolicyScope::User)
            {
                observation.policy_user_blocks += 1;
                continue;
            }
            if !targets.contains(&user_id) {
                targets.push(user_id);
            }
        }
        targets
    }
}

impl webhook_inbox::AdmissionRecorder for AdmissionRecorder {
    fn prepare_admission(self: Arc<Self>, message: &Message) -> Option<AdmissionWrite> {
        let input = Admission::from_message(message);
        Some(Box::new(move |tx: &Tx<'_>, admitted_at: SystemTime| {
            self.record(tx, &input, admitted_at).map_err(BoxError::from)
        }))
    }
}

struct ReturnWindow {
    expired_before_ms: i64,
    cutoff_ms: i64,
    claim_limit: usize,
}
struct Capture<'a> {
    locks: &'a ClaimLocks,
    tx: &'a Tx<'a>,
    input: &'a Admission,
    source_message: &'a str,
    admitted_ms: i64,
}

impl Capture<'_> {
    fn store_targets(
        &self,
        targets: Vec<&str>,
        observation: &mut Observation,
    ) -> Result<(), Error> {
        let input = self.input;
        let now = self.tx.now_ms();
        for target in targets {
            let inserted = self
                .tx
                .execute(
                    CAPTURE_ITEM,
                    params![
                        input.room_id,
                        target,
                        self.source_message,
                        input.source_thread_scope,
                        input.source_thread_id,
                        input.sender_user_id,
                        input.sender_name,
                        self.admitted_ms,
                        now,
                    ],
                )
                .map_err(Error::sql("capture mention inbox item"))?;
            if inserted == 1 {
                observation.stored += 1;
            } else {
                observation.duplicate += 1;
            }
        }
        Ok(())
    }
}
