use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, sleep, sleep_until};

use super::claims::after;
use super::error::StoreError;
use super::holds::Claim;
use super::{CompactionTarget, Shared, Store, required};
use crate::turn_messages::SessionRevision;

const START_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug)]
pub struct PreGeneration<'a> {
    pub session_id: &'a str,
    pub model: &'a str,
    pub input_tokens: i64,
    pub revision: Option<SessionRevision>,
    pub require_budget: bool,
}

impl Store {
    pub async fn compact_before_generation(
        &self,
        request: PreGeneration<'_>,
    ) -> Result<bool, StoreError> {
        let shared = &self.shared;
        let sid = required(request.session_id)?;
        if shared.patcher.is_none() || request.input_tokens <= 0 {
            if request.require_budget {
                return Err(StoreError::BudgetUnavailable);
            }
            return Ok(false);
        }
        if request.require_budget && shared.windows.lookup(shared.model(request.model)).tokens == 0
        {
            return Err(StoreError::NoContextWindow);
        }
        let deadline = after(Instant::now(), shared.compaction.job_timeout);
        shared
            .tasks
            .track_future(shared.pre_generate(sid, request, deadline))
            .await
    }
}

impl Shared {
    async fn pre_generate(
        self: &Arc<Self>,
        sid: &str,
        request: PreGeneration<'_>,
        deadline: Instant,
    ) -> Result<bool, StoreError> {
        let mut claim = self.wait_start(sid, deadline).await?;
        let mut compacted = self.current_input(sid, request, deadline).await?;
        let mut any = false;
        loop {
            if compacted {
                any = true;
            } else if !claim.settle() {
                return Ok(any);
            }
            compacted = claim.take_pending()
                && self
                    .maybe_compact(sid, deadline)
                    .await
                    .map_err(StoreError::Compact)?;
        }
    }

    async fn wait_start(
        self: &Arc<Self>,
        sid: &str,
        deadline: Instant,
    ) -> Result<Claim, StoreError> {
        loop {
            if self.claims().start(sid)? {
                return Ok(Claim::held(Arc::clone(self), sid.to_owned()));
            }
            tokio::select! {
                biased;
                () = self.stop.cancelled() => return Err(StoreError::Closed),
                () = sleep_until(deadline) => return Err(StoreError::StartTimeout),
                () = sleep(START_POLL) => {}
            }
        }
    }

    async fn current_input(
        self: &Arc<Self>,
        sid: &str,
        request: PreGeneration<'_>,
        deadline: Instant,
    ) -> Result<bool, StoreError> {
        if Instant::now() >= deadline {
            return Err(StoreError::Compact(super::error::CompactError::Timeout));
        }
        let (meta, summary_version) = self
            .repo
            .budget_metadata(sid)
            .await
            .map_err(|error| StoreError::Compact(super::error::CompactError::Storage(error)))?;
        let revision = SessionRevision::new(&meta, summary_version);
        if request
            .revision
            .is_some_and(|expected| expected != revision)
        {
            return Ok(true);
        }
        let model = self.model(request.model);
        let decision =
            self.budget()
                .should_compact_current_input(&meta, model, request.input_tokens);
        let target = CompactionTarget {
            sid,
            revision: Some(revision),
        };
        let compacted = self
            .compact_with(target, &decision, deadline)
            .await
            .map_err(StoreError::Compact)?;
        let limit = decision.admission_limit;
        if !compacted && limit > 0 && request.input_tokens >= limit {
            return Err(StoreError::InputBudgetExceeded {
                input_tokens: request.input_tokens,
                limit,
            });
        }
        Ok(compacted)
    }
}
