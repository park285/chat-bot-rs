use std::cmp::Ordering;

use super::memtypes::{ArtifactItem, DecisionItem, Item, OpenItem};

pub const STATUS_ACTIVE: &str = "active";
pub const STATUS_SUPERSEDED: &str = "superseded";
pub const STATUS_RESOLVED: &str = "resolved";
pub const STATUS_ARCHIVED: &str = "archived";
pub const PRIORITY_HIGH: &str = "high";
pub const PRIORITY_NORMAL: &str = "normal";
pub const OWNER_USER: &str = "user";
pub const OWNER_ASSISTANT: &str = "assistant";
pub const OWNER_SHARED: &str = "shared";
pub const OWNER_UNKNOWN: &str = "unknown";

pub trait Ranked: Clone {
    fn item(&self) -> &Item;
    fn item_mut(&mut self) -> &mut Item;

    fn is_active(&self) -> bool {
        self.item().status == STATUS_ACTIVE
    }
}

impl Ranked for Item {
    fn item(&self) -> &Item {
        self
    }

    fn item_mut(&mut self) -> &mut Item {
        self
    }
}

impl Ranked for DecisionItem {
    fn item(&self) -> &Item {
        &self.item
    }

    fn item_mut(&mut self) -> &mut Item {
        &mut self.item
    }
}

impl Ranked for OpenItem {
    fn item(&self) -> &Item {
        &self.item
    }

    fn item_mut(&mut self) -> &mut Item {
        &mut self.item
    }
}

impl Ranked for ArtifactItem {
    fn item(&self) -> &Item {
        &self.item
    }

    fn item_mut(&mut self) -> &mut Item {
        &mut self.item
    }
}

fn priority_rank(item: &Item) -> u8 {
    u8::from(item.priority != PRIORITY_HIGH)
}

fn compare(left: &Item, right: &Item) -> Ordering {
    priority_rank(left)
        .cmp(&priority_rank(right))
        .then_with(|| right.last_touched_turn_id.cmp(&left.last_touched_turn_id))
        .then_with(|| left.id.cmp(&right.id))
}

pub fn sorted<T: Ranked>(items: &[T]) -> Vec<T> {
    let mut sorted = items.to_vec();
    sorted.sort_by(|left, right| compare(left.item(), right.item()));
    sorted
}
