use std::collections::HashSet;

use thiserror::Error;

use super::memtypes::{CanonicalState, GoalPatch, Patch, PatchItem, Turn};
use super::rank::{
    OWNER_ASSISTANT, OWNER_SHARED, OWNER_UNKNOWN, OWNER_USER, PRIORITY_HIGH, PRIORITY_NORMAL,
    Ranked, STATUS_ACTIVE, STATUS_ARCHIVED, STATUS_RESOLVED, STATUS_SUPERSEDED,
};

pub const PATCH_SCHEMA_VERSION: i64 = 1;
pub const PATCH_MERGE_VERSION: i64 = 1;
pub const MAX_PATCH_TEXT_BYTES: usize = 4000;
pub const MAX_PATCH_SUMMARY_BYTES: usize = 6000;
pub const MAX_PATCH_ITEMS_PER_SECTION: usize = 64;
pub const MAX_EVIDENCE_TURN_IDS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PatchError {
    #[error("invalid patch schema")]
    Schema,
    #[error("invalid patch evidence")]
    Evidence,
    #[error("invalid patch target")]
    Target,
}

pub fn validate_patch(
    patch: &Patch,
    state: &CanonicalState,
    turns: &[Turn],
) -> Result<(), PatchError> {
    if !schema_valid(patch) {
        return Err(PatchError::Schema);
    }
    let allowed: HashSet<i64> = turns.iter().map(|turn| turn.turn_id).collect();
    if !evidence_lists(patch).all(|ids| ids.iter().all(|id| allowed.contains(id))) {
        return Err(PatchError::Evidence);
    }
    if targets_valid(patch, state) {
        Ok(())
    } else {
        Err(PatchError::Target)
    }
}

pub fn drop_oversized(patch: &mut Patch) -> usize {
    let before = bounded_upserts(patch);
    let oversized_goal = patch
        .set_session_goal
        .as_ref()
        .and_then(|goal| goal.text.as_deref())
        .is_some_and(|text| !bounded(text));
    if oversized_goal {
        patch.set_session_goal = None;
    }
    patch
        .upsert_decisions
        .retain(|entry| bounded(&entry.decision) && bounded(&entry.topic));
    patch
        .upsert_artifacts
        .retain(|entry| bounded(&entry.kind) && bounded(&entry.name) && bounded(&entry.value));
    before - bounded_upserts(patch)
}

fn bounded_upserts(patch: &Patch) -> usize {
    usize::from(patch.set_session_goal.is_some())
        + patch.upsert_decisions.len()
        + patch.upsert_artifacts.len()
}

fn schema_valid(patch: &Patch) -> bool {
    header_valid(patch)
        && patch.set_session_goal.as_ref().is_none_or(goal_valid)
        && patch.upsert_facts.iter().all(item_valid)
        && patch.upsert_constraints.iter().all(item_valid)
        && patch
            .upsert_decisions
            .iter()
            .all(|entry| item_valid(&entry.item) && !entry.decision.trim().is_empty())
        && patch
            .upsert_open_items
            .iter()
            .all(|entry| item_valid(&entry.item) && valid_owner(&entry.owner))
        && patch.upsert_artifacts.iter().all(|entry| {
            item_valid(&entry.item)
                && !entry.kind.trim().is_empty()
                && !entry.value.trim().is_empty()
        })
}

fn header_valid(patch: &Patch) -> bool {
    let sections = [
        patch.upsert_facts.len(),
        patch.upsert_constraints.len(),
        patch.upsert_decisions.len(),
        patch.upsert_open_items.len(),
        patch.upsert_artifacts.len(),
    ];
    patch.patch_schema_version == PATCH_SCHEMA_VERSION
        && patch.merge_version == PATCH_MERGE_VERSION
        && patch.segment_summary.len() <= MAX_PATCH_SUMMARY_BYTES
        && sections
            .iter()
            .all(|&count| count <= MAX_PATCH_ITEMS_PER_SECTION)
}

fn goal_valid(goal: &GoalPatch) -> bool {
    goal.text
        .as_ref()
        .is_none_or(|text| !text.trim().is_empty())
        && !goal.evidence_turn_ids.is_empty()
        && valid_priority(&goal.priority)
}

const fn bounded(text: &str) -> bool {
    text.len() <= MAX_PATCH_TEXT_BYTES
}

fn item_valid(item: &PatchItem) -> bool {
    !item.text.trim().is_empty()
        && bounded(&item.text)
        && valid_status(&item.status)
        && valid_priority(&item.priority)
        && !item.evidence_turn_ids.is_empty()
        && item.evidence_turn_ids.iter().all(|&id| id > 0)
        && item
            .target_id
            .as_ref()
            .is_none_or(|target| !target.trim().is_empty())
}

pub fn valid_status(status: &str) -> bool {
    [
        STATUS_ACTIVE,
        STATUS_SUPERSEDED,
        STATUS_RESOLVED,
        STATUS_ARCHIVED,
    ]
    .contains(&status.trim())
}

pub fn valid_priority(priority: &str) -> bool {
    [PRIORITY_HIGH, PRIORITY_NORMAL].contains(&priority.trim())
}

pub fn valid_owner(owner: &str) -> bool {
    [OWNER_USER, OWNER_ASSISTANT, OWNER_SHARED, OWNER_UNKNOWN].contains(&owner.trim())
}

fn evidence_lists(patch: &Patch) -> impl Iterator<Item = &[i64]> {
    let goal = patch
        .set_session_goal
        .iter()
        .map(|goal| goal.evidence_turn_ids.as_slice());
    let items = patch
        .upsert_facts
        .iter()
        .chain(&patch.upsert_constraints)
        .chain(patch.upsert_decisions.iter().map(|entry| &entry.item))
        .chain(patch.upsert_open_items.iter().map(|entry| &entry.item))
        .chain(patch.upsert_artifacts.iter().map(|entry| &entry.item))
        .map(|item| item.evidence_turn_ids.as_slice());
    goal.chain(items)
}

fn ids<T: Ranked>(items: &[T]) -> HashSet<&str> {
    items.iter().map(|entry| entry.item().id.as_str()).collect()
}

fn targets_in<'p>(known: &HashSet<&str>, mut patches: impl Iterator<Item = &'p PatchItem>) -> bool {
    patches.all(|patch| {
        patch
            .target_id
            .as_deref()
            .map(str::trim)
            .is_none_or(|target| target.is_empty() || known.contains(target))
    })
}

fn targets_valid(patch: &Patch, state: &CanonicalState) -> bool {
    targets_in(&ids(&state.facts), patch.upsert_facts.iter())
        && targets_in(&ids(&state.constraints), patch.upsert_constraints.iter())
        && targets_in(
            &ids(&state.decisions),
            patch.upsert_decisions.iter().map(|entry| &entry.item),
        )
        && targets_in(
            &ids(&state.open_items),
            patch.upsert_open_items.iter().map(|entry| &entry.item),
        )
        && targets_in(
            &ids(&state.artifacts),
            patch.upsert_artifacts.iter().map(|entry| &entry.item),
        )
}
