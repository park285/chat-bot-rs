use super::memtypes::CanonicalState;
use super::rank::{Ranked, STATUS_ARCHIVED, sorted};

pub const DEFAULT_ACTIVE_CAP: usize = 24;
pub const DEFAULT_INACTIVE_CAP: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrunePolicy {
    pub active_cap: usize,
    pub inactive_cap: usize,
}

impl Default for PrunePolicy {
    fn default() -> Self {
        Self {
            active_cap: DEFAULT_ACTIVE_CAP,
            inactive_cap: DEFAULT_INACTIVE_CAP,
        }
    }
}

pub fn prune_state(state: &mut CanonicalState, policy: PrunePolicy) {
    state.facts = prune(&state.facts, policy);
    state.constraints = prune(&state.constraints, policy);
    state.decisions = prune(&state.decisions, policy);
    state.open_items = prune(&state.open_items, policy);
    state.artifacts = prune(&state.artifacts, policy);
}

fn prune<T: Ranked>(items: &[T], policy: PrunePolicy) -> Vec<T> {
    let (mut active, mut inactive): (Vec<T>, Vec<T>) =
        sorted(items).into_iter().partition(Ranked::is_active);
    if active.len() > policy.active_cap {
        for mut overflow in active.split_off(policy.active_cap) {
            STATUS_ARCHIVED.clone_into(&mut overflow.item_mut().status);
            inactive.push(overflow);
        }
    }
    inactive.truncate(policy.inactive_cap);
    active.append(&mut inactive);
    active
}
