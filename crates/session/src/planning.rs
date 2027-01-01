use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::{
    catalog::{Activation, ActiveSelection, active_selection},
    error::SessionError,
    owner::SessionOwner,
};
use chatbot_state::storage::statedb::Tx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionTarget {
    pub id: String,
    pub scope: String,
    pub creating: bool,
    pub previous_active: Option<ActiveSelection>,
}

#[derive(Clone, Debug)]
pub struct SessionPlan {
    pub target: Arc<SessionTarget>,
    pub pending: Arc<Pending>,
    pub max_count: usize,
    pub activation: Activation,
}

impl PartialEq for SessionPlan {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
            && self.max_count == other.max_count
            && self.activation == other.activation
            && Arc::ptr_eq(&self.pending, &other.pending)
    }
}

impl Eq for SessionPlan {}

impl SessionTarget {
    pub fn newer_selection(
        &self,
        tx: &Tx<'_>,
        owner: SessionOwner<'_>,
    ) -> Result<Option<ActiveSelection>, SessionError> {
        let current = active_selection(tx, owner, tx.now_ms())?;
        Ok(current.filter(|selection| Some(selection) != self.previous_active.as_ref()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Work {
    Ask,
    Draw,
}

impl Work {
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Ask => Self::Draw,
            Self::Draw => Self::Ask,
        }
    }
}

type Key = (String, String, Work);

#[derive(Default, Debug)]
struct Plans {
    entries: BTreeMap<Key, Weak<SessionTarget>>,
    sweep_at: usize,
}

#[derive(Default, Debug)]
pub struct Pending(Mutex<Plans>);

impl Pending {
    pub fn get(&self, owner: SessionOwner<'_>, work: Work) -> Option<Arc<SessionTarget>> {
        let plans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let [room, user] = owner.owned();
        plans
            .entries
            .get(&(room, user, work))
            .and_then(Weak::upgrade)
    }

    pub fn register(&self, owner: SessionOwner<'_>, work: Work, target: &Arc<SessionTarget>) {
        let [room, user] = owner.owned();
        let mut plans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if plans.entries.len() >= plans.sweep_at {
            plans.entries.retain(|_, target| target.strong_count() != 0);
            plans.sweep_at = plans.entries.len().saturating_mul(2).max(64);
        }
        plans
            .entries
            .insert((room, user, work), Arc::downgrade(target));
    }
}
