use chatbot_platform::plaintext;

use super::memtypes::{
    ArtifactItem, CanonicalState, DecisionItem, ExistingIndex, GoalField, GoalPatch, IndexEntry,
    Item, OpenItem, Patch, PatchArtifact, PatchDecision, PatchItem, PatchOpenItem,
};
use super::rank::{Ranked, STATUS_ACTIVE};
use super::validate::MAX_EVIDENCE_TURN_IDS;

pub fn normalize_key(value: &str) -> String {
    plaintext::lower(value.trim())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn composite_key(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| normalize_key(part))
        .collect::<Vec<_>>()
        .join("|")
}

pub fn merge_patch(state: &CanonicalState, patch: &Patch) -> CanonicalState {
    let mut next = state.clone();
    if let Some(goal) = &patch.set_session_goal {
        next.session_goal = Some(apply_goal(next.session_goal.take(), goal));
    }
    upsert("fact", &mut next.facts, &patch.upsert_facts);
    upsert(
        "constraint",
        &mut next.constraints,
        &patch.upsert_constraints,
    );
    upsert("decision", &mut next.decisions, &patch.upsert_decisions);
    upsert("open", &mut next.open_items, &patch.upsert_open_items);
    upsert("artifact", &mut next.artifacts, &patch.upsert_artifacts);
    next
}

fn apply_goal(current: Option<GoalField>, patch: &GoalPatch) -> GoalField {
    let mut goal = current.unwrap_or_default();
    if let Some(text) = &patch.text {
        goal.text.clone_from(text);
    }
    patch.priority.trim().clone_into(&mut goal.priority);
    goal.evidence_turn_ids = union(&goal.evidence_turn_ids, &patch.evidence_turn_ids);
    goal.updated_turn_id = goal
        .updated_turn_id
        .max(max_evidence(&patch.evidence_turn_ids));
    goal
}

trait Mergeable: Ranked {
    type Patch;

    fn base(patch: &Self::Patch) -> &PatchItem;
    fn patch_key(patch: &Self::Patch) -> String;
    fn entry_key(&self) -> String;
    fn assign_extra(&mut self, patch: &Self::Patch);
    fn build(item: Item, patch: &Self::Patch) -> Self;
}

fn upsert<T: Mergeable>(prefix: &str, items: &mut Vec<T>, patches: &[T::Patch]) {
    let mut sequence = items
        .iter()
        .map(|entry| parse_id_sequence(&entry.item().id))
        .fold(0_i64, i64::max);
    let mut keys: Vec<String> = items.iter().map(T::entry_key).collect();
    for patch in patches {
        let base = T::base(patch);
        let target = base.target_id.as_deref();
        let index = if let Some(index) = locate(items, &keys, target, &T::patch_key(patch)) {
            let entry = &mut items[index];
            entry.assign_extra(patch);
            touch(entry.item_mut(), base);
            index
        } else {
            sequence = sequence.wrapping_add(1);
            items.push(T::build(new_item(next_id(prefix, sequence), base), patch));
            keys.push(String::new());
            items.len() - 1
        };
        keys[index] = items[index].entry_key();
    }
}

fn touch(item: &mut Item, patch: &PatchItem) {
    item.text.clone_from(&patch.text);
    patch.status.trim().clone_into(&mut item.status);
    patch.priority.trim().clone_into(&mut item.priority);
    item.evidence_turn_ids = union(&item.evidence_turn_ids, &patch.evidence_turn_ids);
    item.last_touched_turn_id = item
        .last_touched_turn_id
        .max(max_evidence(&patch.evidence_turn_ids));
}

fn new_item(id: String, patch: &PatchItem) -> Item {
    Item {
        id,
        text: patch.text.clone(),
        status: patch.status.trim().to_owned(),
        priority: patch.priority.trim().to_owned(),
        last_touched_turn_id: max_evidence(&patch.evidence_turn_ids),
        evidence_turn_ids: union(&[], &patch.evidence_turn_ids),
    }
}

fn locate<T: Mergeable>(
    items: &[T],
    keys: &[String],
    target_id: Option<&str>,
    key: &str,
) -> Option<usize> {
    let target = target_id.map_or("", str::trim);
    if target.is_empty() {
        items
            .iter()
            .zip(keys)
            .position(|(entry, entry_key)| entry.item().status == STATUS_ACTIVE && entry_key == key)
    } else {
        items.iter().position(|entry| entry.item().id == target)
    }
}

fn next_id(prefix: &str, sequence: i64) -> String {
    format!("{prefix}_{sequence:03}")
}

fn parse_id_sequence(id: &str) -> i64 {
    let trimmed = id.trim();
    if !trimmed.contains('_') {
        return 0;
    }
    trimmed
        .rsplit('_')
        .next()
        .and_then(|last| last.parse::<i64>().ok())
        .unwrap_or(0)
}

fn union(left: &[i64], right: &[i64]) -> Vec<i64> {
    let mut merged = [left, right].concat();
    merged.sort_unstable();
    merged.dedup();
    let older = merged.len().saturating_sub(MAX_EVIDENCE_TURN_IDS);
    merged.drain(..older);
    merged
}

fn max_evidence(ids: &[i64]) -> i64 {
    ids.iter().copied().fold(0, i64::max)
}

impl Mergeable for Item {
    type Patch = PatchItem;

    fn base(patch: &PatchItem) -> &PatchItem {
        patch
    }

    fn patch_key(patch: &PatchItem) -> String {
        normalize_key(&patch.text)
    }

    fn entry_key(&self) -> String {
        normalize_key(&self.text)
    }

    fn assign_extra(&mut self, _: &PatchItem) {}

    fn build(item: Item, _: &PatchItem) -> Self {
        item
    }
}

impl Mergeable for DecisionItem {
    type Patch = PatchDecision;

    fn base(patch: &PatchDecision) -> &PatchItem {
        &patch.item
    }

    fn patch_key(patch: &PatchDecision) -> String {
        composite_key(&[&patch.topic, &patch.decision])
    }

    fn entry_key(&self) -> String {
        composite_key(&[&self.topic, &self.decision])
    }

    fn assign_extra(&mut self, patch: &PatchDecision) {
        self.topic.clone_from(&patch.topic);
        self.decision.clone_from(&patch.decision);
    }

    fn build(item: Item, patch: &PatchDecision) -> Self {
        Self {
            item,
            topic: patch.topic.clone(),
            decision: patch.decision.clone(),
        }
    }
}

impl Mergeable for OpenItem {
    type Patch = PatchOpenItem;

    fn base(patch: &PatchOpenItem) -> &PatchItem {
        &patch.item
    }

    fn patch_key(patch: &PatchOpenItem) -> String {
        composite_key(&[&patch.owner, &patch.item.text])
    }

    fn entry_key(&self) -> String {
        composite_key(&[&self.owner, &self.item.text])
    }

    fn assign_extra(&mut self, patch: &PatchOpenItem) {
        patch.owner.trim().clone_into(&mut self.owner);
    }

    fn build(item: Item, patch: &PatchOpenItem) -> Self {
        Self {
            item,
            owner: patch.owner.trim().to_owned(),
        }
    }
}

impl Mergeable for ArtifactItem {
    type Patch = PatchArtifact;

    fn base(patch: &PatchArtifact) -> &PatchItem {
        &patch.item
    }

    fn patch_key(patch: &PatchArtifact) -> String {
        composite_key(&[&patch.kind, &patch.name, &patch.value])
    }

    fn entry_key(&self) -> String {
        composite_key(&[&self.kind, &self.name, &self.value])
    }

    fn assign_extra(&mut self, patch: &PatchArtifact) {
        self.name.clone_from(&patch.name);
        self.kind.clone_from(&patch.kind);
        self.value.clone_from(&patch.value);
    }

    fn build(item: Item, patch: &PatchArtifact) -> Self {
        Self {
            item,
            name: patch.name.clone(),
            kind: patch.kind.clone(),
            value: patch.value.clone(),
        }
    }
}

pub fn build_existing_index(state: &CanonicalState) -> ExistingIndex {
    ExistingIndex {
        facts: state.facts.iter().map(text_entry).collect(),
        constraints: state.constraints.iter().map(text_entry).collect(),
        decisions: state
            .decisions
            .iter()
            .map(|entry| IndexEntry {
                id: entry.item.id.clone(),
                key: entry.entry_key(),
                topic: entry.topic.clone(),
                text: entry.decision.clone(),
                ..IndexEntry::default()
            })
            .collect(),
        artifacts: state
            .artifacts
            .iter()
            .map(|entry| IndexEntry {
                id: entry.item.id.clone(),
                key: entry.entry_key(),
                name: entry.name.clone(),
                kind: entry.kind.clone(),
                value: entry.value.clone(),
                ..IndexEntry::default()
            })
            .collect(),
        open_items: state
            .open_items
            .iter()
            .map(|entry| IndexEntry {
                id: entry.item.id.clone(),
                key: entry.entry_key(),
                text: entry.item.text.clone(),
                ..IndexEntry::default()
            })
            .collect(),
    }
}

fn text_entry(item: &Item) -> IndexEntry {
    IndexEntry {
        id: item.id.clone(),
        key: item.entry_key(),
        text: item.text.clone(),
        ..IndexEntry::default()
    }
}
