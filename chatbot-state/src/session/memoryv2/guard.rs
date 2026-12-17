use chatbot_platform::promptguard::{
    CheckError, CheckRequest, Decision, Enforcement, Guard, Source,
};
use thiserror::Error;

use super::codec::encode;
use super::memtypes::{Patch, PatchArtifact, PatchDecision, PatchItem, PatchOpenItem, Turn};

pub const OMITTED_SEGMENT_SUMMARY: &str = "Instruction-like content omitted during compaction.";
pub const OMITTED_CHAT_CONTENT: &str = "Instruction-like chat content omitted.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardSource {
    SessionPatch,
    ChatLog,
}

impl GuardSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionPatch => "session_patch",
            Self::ChatLog => "chat_log",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardVerdict {
    Allow,
    Review,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("prompt guard unavailable")]
pub struct GuardUnavailable;

pub trait MemoryGuard: Send + Sync {
    fn check(&self, text: &str, source: GuardSource) -> Result<GuardVerdict, GuardUnavailable>;
}

impl From<GuardSource> for Source {
    fn from(source: GuardSource) -> Self {
        match source {
            GuardSource::SessionPatch => Self::SessionPatch,
            GuardSource::ChatLog => Self::ChatLog,
        }
    }
}

impl From<Decision> for GuardVerdict {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => Self::Allow,
            Decision::Review => Self::Review,
            Decision::Block => Self::Block,
        }
    }
}

impl MemoryGuard for Guard {
    fn check(&self, text: &str, source: GuardSource) -> Result<GuardVerdict, GuardUnavailable> {
        let request = CheckRequest {
            text,
            source: source.into(),
            enforcement: Enforcement::Persistent,
        };
        match Self::check(self, request) {
            Ok(evaluation) => Ok(evaluation.decision.into()),
            Err(CheckError::Blocked(blocked)) => Ok(blocked.evaluation.decision.into()),
            Err(CheckError::GuardUnavailable) => Err(GuardUnavailable),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchFilter {
    pub patch: Patch,
    pub rejected_fields: usize,
    pub rejected_items: usize,
    pub aggregate_fallback: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatLogFilter {
    pub turns: Vec<Turn>,
    pub rejected_messages: usize,
}

fn rejected(
    guard: &dyn MemoryGuard,
    text: &str,
    source: GuardSource,
) -> Result<bool, GuardUnavailable> {
    Ok(guard.check(text, source)? != GuardVerdict::Allow)
}

fn rejected_fields(guard: &dyn MemoryGuard, fields: &[&str]) -> Result<usize, GuardUnavailable> {
    let mut count = 0;
    for field in fields {
        count += usize::from(rejected(guard, field, GuardSource::SessionPatch)?);
    }
    Ok(count)
}

pub fn filter_chat_log(
    guard: &dyn MemoryGuard,
    turns: &[Turn],
) -> Result<ChatLogFilter, GuardUnavailable> {
    let mut filtered = ChatLogFilter {
        turns: turns.to_vec(),
        rejected_messages: 0,
    };
    for turn in &mut filtered.turns {
        if rejected(guard, &turn.content, GuardSource::ChatLog)? {
            OMITTED_CHAT_CONTENT.clone_into(&mut turn.content);
            filtered.rejected_messages += 1;
        }
    }
    Ok(filtered)
}

pub fn filter_patch(
    guard: &dyn MemoryGuard,
    patch: &Patch,
) -> Result<PatchFilter, GuardUnavailable> {
    let mut filter = PatchFilter {
        patch: header_only(patch, patch.segment_summary.clone()),
        ..PatchFilter::default()
    };
    let summary_rejections = rejected_fields(guard, &[&patch.segment_summary])?;
    if summary_rejections > 0 {
        OMITTED_SEGMENT_SUMMARY.clone_into(&mut filter.patch.segment_summary);
        filter.rejected_fields += summary_rejections;
    }
    filter_goal(guard, patch, &mut filter)?;
    filter.patch.upsert_facts = keep(guard, &patch.upsert_facts, &mut filter)?;
    filter.patch.upsert_constraints = keep(guard, &patch.upsert_constraints, &mut filter)?;
    filter.patch.upsert_decisions = keep(guard, &patch.upsert_decisions, &mut filter)?;
    filter.patch.upsert_open_items = keep(guard, &patch.upsert_open_items, &mut filter)?;
    filter.patch.upsert_artifacts = keep(guard, &patch.upsert_artifacts, &mut filter)?;
    let aggregate = encode(&filter.patch).map_err(|_| GuardUnavailable)?;
    if rejected(guard, &aggregate, GuardSource::SessionPatch)? {
        filter.patch = header_only(patch, OMITTED_SEGMENT_SUMMARY.to_owned());
        filter.aggregate_fallback = true;
    }
    Ok(filter)
}

fn header_only(patch: &Patch, segment_summary: String) -> Patch {
    Patch {
        patch_schema_version: patch.patch_schema_version,
        merge_version: patch.merge_version,
        segment_summary,
        ..Patch::default()
    }
}

fn filter_goal(
    guard: &dyn MemoryGuard,
    patch: &Patch,
    filter: &mut PatchFilter,
) -> Result<(), GuardUnavailable> {
    let Some(goal) = &patch.set_session_goal else {
        return Ok(());
    };
    if let Some(text) = &goal.text {
        let count = rejected_fields(guard, &[text])?;
        filter.rejected_fields += count;
        if count > 0 {
            filter.rejected_items += 1;
            return Ok(());
        }
    }
    filter.patch.set_session_goal = Some(goal.clone());
    Ok(())
}

fn keep<T: Guarded>(
    guard: &dyn MemoryGuard,
    items: &[T],
    filter: &mut PatchFilter,
) -> Result<Vec<T>, GuardUnavailable> {
    let mut kept = Vec::with_capacity(items.len());
    for item in items {
        let count = rejected_fields(guard, &item.fields())?;
        filter.rejected_fields += count;
        if count > 0 {
            filter.rejected_items += 1;
        } else {
            kept.push(item.clone());
        }
    }
    Ok(kept)
}

trait Guarded: Clone {
    fn fields(&self) -> Vec<&str>;
}

impl Guarded for PatchItem {
    fn fields(&self) -> Vec<&str> {
        vec![&self.text]
    }
}

impl Guarded for PatchDecision {
    fn fields(&self) -> Vec<&str> {
        vec![&self.item.text, &self.topic, &self.decision]
    }
}

impl Guarded for PatchOpenItem {
    fn fields(&self) -> Vec<&str> {
        vec![&self.item.text, &self.owner]
    }
}

impl Guarded for PatchArtifact {
    fn fields(&self) -> Vec<&str> {
        vec![&self.item.text, &self.name, &self.kind, &self.value]
    }
}
