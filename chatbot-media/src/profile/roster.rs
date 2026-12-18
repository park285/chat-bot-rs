use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;

use super::designated::Index;

pub type RoomNames = HashMap<String, String>;

pub const DEFAULT_HISTORY_LIMIT: NonZeroUsize = NonZeroUsize::new(50).expect("50 is non-zero");
pub const MAX_HISTORY_LIMIT: NonZeroUsize = NonZeroUsize::new(1000).expect("1000 is non-zero");

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Roster {
    designated: HashMap<String, RoomNames>,
    index: Index,
    history_limits: HashMap<String, HashMap<String, NonZeroUsize>>,
}

fn room_scoped(composite: &str) -> Option<(&str, &str)> {
    let (room, user) = composite.trim().split_once('/')?;
    let (room, user) = (room.trim(), user.trim());
    (!room.is_empty() && !user.is_empty()).then_some((room, user))
}

impl Roster {
    pub fn from_room_scoped(
        designated_names: &BTreeMap<String, String>,
        history_limits: &BTreeMap<String, usize>,
    ) -> Self {
        let mut designated: HashMap<String, RoomNames> = HashMap::new();
        for (composite, name) in designated_names {
            let name = name.trim();
            if let Some((room, user)) = room_scoped(composite).filter(|_| !name.is_empty()) {
                designated
                    .entry(room.to_owned())
                    .or_default()
                    .insert(user.to_owned(), name.to_owned());
            }
        }
        let mut limits: HashMap<String, HashMap<String, NonZeroUsize>> = HashMap::new();
        for (composite, limit) in history_limits {
            if let (Some((room, user)), Some(limit)) =
                (room_scoped(composite), NonZeroUsize::new(*limit))
            {
                limits
                    .entry(room.to_owned())
                    .or_default()
                    .insert(user.to_owned(), limit);
            }
        }
        let roster = Self::new(designated, limits);
        roster.log_index();
        roster
    }

    fn log_index(&self) {
        if self.index.is_empty() {
            return;
        }
        let entries: usize = self.designated.values().map(HashMap::len).sum();
        tracing::info!(
            rooms = self.index.rooms(),
            distinct_names = self.index.names(),
            entries,
            "designated_name_index_built"
        );
    }

    pub fn new(
        designated: HashMap<String, RoomNames>,
        history_limits: HashMap<String, HashMap<String, NonZeroUsize>>,
    ) -> Self {
        let (index, _) = Index::build(&designated);
        Self {
            designated,
            index,
            history_limits,
        }
    }

    pub fn designated_names(&self, room_id: &str) -> Option<&RoomNames> {
        self.designated.get(room_id.trim())
    }

    pub fn reverse_lookup(&self, room_id: &str, query: &str) -> &[String] {
        self.index.lookup(room_id, query)
    }

    pub fn history_limit(&self, room_id: &str, user_id: &str) -> NonZeroUsize {
        self.history_limits
            .get(room_id.trim())
            .and_then(|users| users.get(user_id.trim()))
            .copied()
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .min(MAX_HISTORY_LIMIT)
    }
}
