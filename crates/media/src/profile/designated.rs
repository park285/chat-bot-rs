use std::collections::HashMap;

use super::roster::RoomNames;

#[cfg(test)]
mod tests;

type NameIndex = HashMap<String, Vec<String>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    rooms: HashMap<String, NameIndex>,
}

impl Index {
    pub fn build(room_scoped: &HashMap<String, RoomNames>) -> Self {
        let mut index = Self::default();
        for (room, users) in room_scoped {
            let room = room.trim();
            if !room.is_empty() {
                index.insert_room(room, users);
            }
        }
        index
            .rooms
            .values_mut()
            .flat_map(HashMap::values_mut)
            .for_each(|user_ids| user_ids.sort_unstable());
        index
    }

    fn insert_room(&mut self, room: &str, users: &RoomNames) {
        for (user, name) in users {
            let (user, name) = (user.trim(), name.trim());
            if user.is_empty() || name.is_empty() {
                continue;
            }
            self.rooms
                .entry(room.to_owned())
                .or_default()
                .entry(search_key(name))
                .or_default()
                .push(user.to_owned());
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
    }

    pub fn rooms(&self) -> usize {
        self.rooms.len()
    }

    pub fn names(&self) -> usize {
        self.rooms.values().map(HashMap::len).sum()
    }

    pub fn lookup(&self, room_id: &str, query: &str) -> &[String] {
        let target = search_key(query);
        if target.is_empty() {
            return &[];
        }
        self.rooms
            .get(room_id.trim())
            .and_then(|names| names.get(&target))
            .map_or(&[], Vec::as_slice)
    }
}

pub fn search_key(value: &str) -> String {
    value.split_whitespace().collect()
}
