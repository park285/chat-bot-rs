use std::collections::HashSet;
use std::time::Duration;

use chatbot_features::types::normalize_string_set;
use chatbot_platform::mention_digest::{MAX_CLAIM_ITEMS, PolicyScope};

#[cfg_attr(test, derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub disabled_room_ids: Vec<String>,
    pub disabled_user_ids: Vec<String>,
    pub banned_user_ids: Vec<String>,
    pub banned_room_ids: Vec<String>,
    pub recent_window: Duration,
    pub retention: Duration,
    pub claim_limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessPolicy {
    disabled_room_ids: HashSet<String>,
    disabled_user_ids: HashSet<String>,
}

impl AccessPolicy {
    pub fn new<S: AsRef<str>>(disabled_room_ids: &[S], disabled_user_ids: &[S]) -> Self {
        Self {
            disabled_room_ids: normalize_string_set(disabled_room_ids),
            disabled_user_ids: normalize_string_set(disabled_user_ids),
        }
    }

    pub fn allows(&self, room_id: &str, user_id: &str) -> bool {
        self.blocked_scope(room_id, user_id).is_none()
    }

    pub fn blocked_scope(&self, room_id: &str, user_id: &str) -> Option<PolicyScope> {
        if self.disabled_room(room_id) {
            Some(PolicyScope::Room)
        } else if self.disabled_user_ids.contains(user_id.trim()) {
            Some(PolicyScope::User)
        } else {
            None
        }
    }

    pub fn disabled_room(&self, room_id: &str) -> bool {
        self.disabled_room_ids.contains(room_id.trim())
    }
}

#[derive(Clone, Debug)]
pub struct Normalized {
    pub(super) access: AccessPolicy,
    banned_user_ids: HashSet<String>,
    banned_room_ids: HashSet<String>,
    pub(super) recent_window: Duration,
    pub(super) retention: Duration,
    pub(super) claim_limit: usize,
}

impl Normalized {
    pub(super) fn new(policy: &Policy) -> Self {
        let claim_limit = match policy.claim_limit {
            limit @ 1..=MAX_CLAIM_ITEMS => limit,
            _ => MAX_CLAIM_ITEMS,
        };
        Self {
            access: AccessPolicy::new(&policy.disabled_room_ids, &policy.disabled_user_ids),
            banned_user_ids: normalize_string_set(&policy.banned_user_ids),
            banned_room_ids: normalize_string_set(&policy.banned_room_ids),
            recent_window: policy.recent_window,
            retention: policy.retention,
            claim_limit,
        }
    }

    pub(super) fn banned_user(&self, user_id: &str) -> bool {
        self.banned_user_ids.contains(user_id.trim())
    }

    pub(super) fn banned_room(&self, room_id: &str) -> bool {
        self.banned_room_ids.contains(room_id.trim())
    }
}
