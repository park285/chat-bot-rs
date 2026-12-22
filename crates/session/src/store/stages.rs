use chatbot_provider::ai::CompletionRequest;

use super::super::memoryv2::memtypes::{Patch, Snapshot, Turn};
use super::super::memoryv2::{
    CommitParams, CompactPrefix, CompactedBatch, OMITTED_CHAT_CONTENT, OMITTED_SEGMENT_SUMMARY,
    PatchGenerationError, PatchInput, build_existing_index, drop_oversized, filter_chat_log,
    filter_patch, merge_patch, prune_state, validate_patch,
};
use super::Shared;
use super::error::CompactError;
use crate::prompt::TemplateError;

pub(super) type Params = CommitParams;

pub(super) struct Batch {
    pub(super) sid: String,
    pub(super) snapshot: Snapshot,
    pub(super) prefix: CompactPrefix,
}

pub(super) struct Prepared {
    batch: Batch,
    pub(super) request: CompletionRequest,
    rejected_messages: usize,
    oversized_messages: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Omitted {
    pub(super) rejected_fields: usize,
    pub(super) rejected_items: usize,
    pub(super) aggregate_fallback: bool,
    pub(super) oversized_items: usize,
}

impl Omitted {
    pub(super) const fn reportable(&self) -> bool {
        self.rejected_fields > 0 || self.aggregate_fallback || self.oversized_items > 0
    }
}

pub(super) struct Finished {
    pub(super) omitted: Option<Omitted>,
    pub(super) params: Result<CommitParams, CompactError>,
}

pub(super) fn prepare(shared: &Shared, batch: Batch) -> Result<Prepared, CompactError> {
    let patcher = shared.patcher.as_ref().ok_or(CompactError::Generation)?;
    let filtered = filter_chat_log(shared.guard.as_ref(), &batch.prefix.turns)
        .map_err(|_| CompactError::GuardUnavailable)?;
    let index = build_existing_index(&batch.snapshot.state);
    let mut turns = filtered.turns;
    let mut oversized_messages = 0;
    let request = loop {
        let input = PatchInput {
            state: &batch.snapshot.state,
            index: &index,
            turns: &turns,
        };
        match patcher.request(input) {
            Err(PatchGenerationError::Prompt(TemplateError::TooLarge { .. }))
                if omit_largest(&mut turns) =>
            {
                oversized_messages += 1;
            }
            rendered => break rendered.map_err(|_| CompactError::Request)?,
        }
    };
    Ok(Prepared {
        batch,
        request,
        rejected_messages: filtered.rejected_messages,
        oversized_messages,
    })
}

impl Prepared {
    pub(super) fn report_omissions(&self) {
        if self.rejected_messages > 0 {
            tracing::warn!(
                rejected_messages = self.rejected_messages,
                "session_memoryv2_chat_content_omitted"
            );
        }
        if self.oversized_messages > 0 {
            tracing::warn!(
                oversized_messages = self.oversized_messages,
                "session_memoryv2_chat_content_oversized"
            );
        }
    }
}

fn omit_largest(turns: &mut [Turn]) -> bool {
    match turns.iter_mut().max_by_key(|turn| turn.content.len()) {
        Some(turn) if turn.content.len() > OMITTED_CHAT_CONTENT.len() => {
            OMITTED_CHAT_CONTENT.clone_into(&mut turn.content);
            true
        }
        _ => false,
    }
}

pub(super) fn finish(shared: &Shared, prepared: &Prepared, text: &str) -> Finished {
    let mut omitted = None;
    let batch = &prepared.batch;
    let params = persistable(shared, batch, text, &mut omitted)
        .and_then(|patch| commit_params(shared, batch, &patch));
    Finished { omitted, params }
}

fn persistable(
    shared: &Shared,
    batch: &Batch,
    text: &str,
    omitted: &mut Option<Omitted>,
) -> Result<Patch, CompactError> {
    let patcher = shared.patcher.as_ref().ok_or(CompactError::Generation)?;
    let mut patch = patcher.parse(text).map_err(|error| match error {
        PatchGenerationError::Restricted => CompactError::Restricted,
        PatchGenerationError::Decode(source) => CompactError::Decode(source),
        _ => CompactError::Generation,
    })?;
    let oversized_items = drop_oversized(&mut patch);
    validate_patch(&patch, &batch.snapshot.state, &batch.prefix.turns)
        .map_err(CompactError::Invalid)?;
    let filter =
        filter_patch(shared.guard.as_ref(), &patch).map_err(|_| CompactError::GuardUnavailable)?;
    *omitted = Some(Omitted {
        rejected_fields: filter.rejected_fields,
        rejected_items: filter.rejected_items,
        aggregate_fallback: filter.aggregate_fallback,
        oversized_items,
    });
    if carries_content(&patch) && !carries_content(&filter.patch) {
        return Err(CompactError::FullyOmitted);
    }
    Ok(filter.patch)
}

fn commit_params(
    shared: &Shared,
    batch: &Batch,
    patch: &Patch,
) -> Result<CommitParams, CompactError> {
    let mut next_state = merge_patch(&batch.snapshot.state, patch);
    prune_state(&mut next_state, shared.prune);
    CommitParams::compacted(&CompactedBatch {
        sid: &batch.sid,
        state_meta: &batch.snapshot.state_meta,
        prefix: &batch.prefix.turns,
        replay: batch.prefix.replay,
        patch,
        next_state: &next_state,
        ttl_seconds: shared.ttl_seconds,
    })
    .map_err(CompactError::Storage)
}

pub(super) fn carries_content(patch: &Patch) -> bool {
    if patch.set_session_goal.is_some()
        || !patch.upsert_facts.is_empty()
        || !patch.upsert_constraints.is_empty()
        || !patch.upsert_decisions.is_empty()
        || !patch.upsert_open_items.is_empty()
        || !patch.upsert_artifacts.is_empty()
    {
        return true;
    }
    let summary = patch.segment_summary.trim();
    !summary.is_empty() && summary != OMITTED_SEGMENT_SUMMARY
}
