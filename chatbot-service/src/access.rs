use std::collections::{BTreeMap, HashMap, HashSet};

use chatbot_features::types::{MessageContext, normalize_string_set};
use chatbot_platform::digest::log_ref;
use chatbot_platform::observability::{Event, Metrics};

pub type RoomScoped<V> = HashMap<String, HashMap<String, V>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessLists {
    banned_users: HashSet<String>,
    banned_rooms: HashSet<String>,
    quota_exempt_rooms: HashSet<String>,
    quota_exempt_users: HashSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Banned {
    User,
    Room,
}

impl AccessLists {
    pub fn new<S: AsRef<str>>(
        banned_users: &[S],
        banned_rooms: &[S],
        exempt_rooms: &[S],
        exempt_users: &[S],
    ) -> Self {
        Self {
            banned_users: normalize_string_set(banned_users),
            banned_rooms: normalize_string_set(banned_rooms),
            quota_exempt_rooms: normalize_string_set(exempt_rooms),
            quota_exempt_users: normalize_string_set(exempt_users),
        }
    }

    pub fn banned(&self, meta: &MessageContext) -> Option<Banned> {
        if self.banned_users.contains(meta.user_id.trim()) {
            Some(Banned::User)
        } else if self.banned_rooms.contains(meta.room_id.trim()) {
            Some(Banned::Room)
        } else {
            None
        }
    }

    pub fn reject_if_banned(&self, metrics: &Metrics, meta: &MessageContext) -> bool {
        let Some(banned) = self.banned(meta) else {
            return false;
        };
        metrics.count(Event::BotIgnored);
        let user_id = log_ref(&meta.user_id);
        match banned {
            Banned::User => tracing::info!(
                room = %meta.room_id,
                user_id = %user_id,
                room_type = %meta.room_type,
                chat_log_id = %meta.chat_log_id,
                "bot_ask_rejected_banned_user"
            ),
            Banned::Room => tracing::info!(
                room = %meta.room_id,
                user_id = %user_id,
                room_type = %meta.room_type,
                chat_log_id = %meta.chat_log_id,
                "bot_ask_rejected_banned_room"
            ),
        }
        true
    }

    pub fn quota_exempt(&self, meta: &MessageContext) -> bool {
        self.quota_exempt_rooms.contains(meta.room_id.trim())
            || self.quota_exempt_users.contains(meta.user_id.trim())
    }
}

fn room_scoped<V: Clone>(
    flat: &BTreeMap<String, V>,
    keep: impl Fn(&V) -> Option<V>,
) -> RoomScoped<V> {
    let mut scoped: RoomScoped<V> = HashMap::new();
    for (composite, value) in flat {
        let Some((room, user)) = composite.trim().split_once('/') else {
            continue;
        };
        let (room, user) = (room.trim(), user.trim());
        let Some(value) = keep(value) else {
            continue;
        };
        if room.is_empty() || user.is_empty() {
            continue;
        }
        scoped
            .entry(room.to_owned())
            .or_default()
            .insert(user.to_owned(), value);
    }
    scoped
}

pub fn room_scoped_names(flat: &BTreeMap<String, String>) -> RoomScoped<String> {
    room_scoped(flat, |name| {
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    })
}

pub fn room_scoped_limits(flat: &BTreeMap<String, usize>) -> RoomScoped<usize> {
    room_scoped(flat, |limit| (*limit > 0).then_some(*limit))
}
