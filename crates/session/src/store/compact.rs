use std::sync::Arc;

use chatbot_platform::digest::log_ref;
use chatbot_provider::ai::CompletionRequest;
use tokio::time::{Instant, sleep_until};

use super::super::memoryv2::memtypes::{RecentMeta, Snapshot};
use super::super::memoryv2::{
    ContextError, PrefixTargets, TriggerDecision, choose_prefix_to_compact,
};
use super::claims::CommitHold;
use super::error::CompactError;
use super::stages::{self, Batch, Finished, Omitted};
use super::{CompactionTarget, Shared};
use crate::SessionRevision;

impl Shared {
    pub(crate) async fn maybe_compact(
        self: &Arc<Self>,
        sid: &str,
        deadline: Instant,
    ) -> Result<bool, CompactError> {
        let runs = self.policy.max_sequential_compactions.max(1);
        let mut compacted = false;
        for _ in 0..runs {
            let meta = self.recent_meta(sid, deadline).await?;
            let decision = self.budget().should_compact(&meta, &self.default_model);
            let target = CompactionTarget {
                sid,
                revision: None,
            };
            if !self.compact_with(target, &decision, deadline).await? {
                return Ok(compacted);
            }
            compacted = true;
        }
        Ok(compacted)
    }

    pub(super) async fn recent_meta(
        &self,
        sid: &str,
        deadline: Instant,
    ) -> Result<RecentMeta, CompactError> {
        if Instant::now() >= deadline {
            return Err(CompactError::Timeout);
        }
        self.repo
            .load_recent_meta(sid)
            .await
            .map_err(CompactError::Storage)
    }

    pub(crate) async fn compact_with(
        self: &Arc<Self>,
        target: CompactionTarget<'_>,
        decision: &TriggerDecision,
        deadline: Instant,
    ) -> Result<bool, CompactError> {
        let CompactionTarget { sid, revision } = target;
        if decision.used_fallback_window {
            tracing::warn!(
                sid_ref = %log_ref(sid),
                model = %decision.model,
                context_window = decision.context_window,
                projected_next_input = decision.projected_next_input,
                "session_memoryv2_context_window_fallback"
            );
        }
        if !decision.should_compact() {
            return Ok(false);
        }
        let snapshot = self.repo.load(sid).await.map_err(CompactError::Storage)?;
        if revision.is_some_and(|expected| expected != SessionRevision::from_snapshot(&snapshot)) {
            return Ok(true);
        }
        self.compact_snapshot(sid, snapshot, deadline).await
    }

    const fn targets(&self) -> PrefixTargets {
        PrefixTargets {
            tail_exchanges: self.policy.target_tail_exchanges,
            tail_tokens: self.policy.target_tail_tokens,
            min_replay: self.policy.compact_min_replay_tokens,
            max_replay: self.policy.compact_max_replay_tokens,
        }
    }

    async fn compact_snapshot(
        self: &Arc<Self>,
        sid: &str,
        snapshot: Snapshot,
        deadline: Instant,
    ) -> Result<bool, CompactError> {
        let prefix = choose_prefix_to_compact(&snapshot.recent, self.targets());
        if prefix.turns.is_empty() || prefix.replay == 0 || self.patcher.is_none() {
            return Ok(false);
        }
        let batch = Batch {
            sid: sid.to_owned(),
            snapshot,
            prefix,
        };
        let prepared = self
            .stage(deadline, move |shared| stages::prepare(shared, batch))
            .await??;
        prepared.report_omissions();
        let text = self.generate(&prepared.request, deadline).await?;
        let finished = self
            .stage(deadline, move |shared| {
                stages::finish(shared, &prepared, &text)
            })
            .await?;
        let params = settle_finish(finished)?;
        self.commit(sid, params, deadline).await?;
        Ok(true)
    }

    async fn commit(
        self: &Arc<Self>,
        sid: &str,
        params: stages::Params,
        deadline: Instant,
    ) -> Result<(), CompactError> {
        let hold = CommitHold::begin(Arc::clone(self), sid);
        let shared = Arc::clone(self);
        self.tasks
            .spawn(async move {
                let committed = shared.repo.commit_compaction(params, Some(deadline)).await;
                drop(hold);
                committed
            })
            .await
            .map_err(|_| CompactError::Panicked)?
            .map_err(commit_error)
    }

    async fn stage<T, F>(self: &Arc<Self>, deadline: Instant, work: F) -> Result<T, CompactError>
    where
        F: FnOnce(&Self) -> T + Send + 'static,
        T: Send + 'static,
    {
        let permit = tokio::select! {
            biased;
            () = self.stop.cancelled() => return Err(CompactError::Canceled),
            () = sleep_until(deadline) => return Err(CompactError::Timeout),
            permit = Arc::clone(&self.cpu).acquire_owned() => permit.map_err(|_| CompactError::Canceled)?,
        };
        let shared = Arc::clone(self);
        self.tasks
            .spawn_blocking(move || {
                let _permit = permit;
                work(&shared)
            })
            .await
            .map_err(|_| CompactError::Panicked)
    }

    async fn generate(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<String, CompactError> {
        let patcher = self.patcher.as_ref().ok_or(CompactError::Generation)?;
        if Instant::now() >= deadline {
            return Err(CompactError::Timeout);
        }
        tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(CompactError::Canceled),
            () = sleep_until(deadline) => Err(CompactError::Timeout),
            text = patcher.complete(request, deadline) => {
                text.map_err(|error| CompactError::Provider(Arc::new(error)))
            }
        }
    }
}

fn settle_finish(finished: Finished) -> Result<stages::Params, CompactError> {
    if let Some(omitted) = finished.omitted.filter(Omitted::reportable) {
        tracing::warn!(
            rejected_fields = omitted.rejected_fields,
            rejected_items = omitted.rejected_items,
            aggregate_fallback = omitted.aggregate_fallback,
            oversized_items = omitted.oversized_items,
            "session_memoryv2_patch_content_omitted"
        );
    }
    finished.params
}

const fn commit_error(error: ContextError) -> CompactError {
    match error {
        ContextError::Expired => CompactError::Timeout,
        other => CompactError::Storage(other),
    }
}
