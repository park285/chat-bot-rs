use std::collections::HashMap;

#[cfg(test)]
mod tests;

type NameIndex = HashMap<String, Vec<String>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    rooms: HashMap<String, NameIndex>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub rooms: usize,
    pub entries: usize,
    pub dropped: usize,
}

impl Index {
    pub fn build<Rooms, Room, Users, User, Name>(room_scoped: Rooms) -> (Self, Stats)
    where
        Rooms: IntoIterator<Item = (Room, Users)>,
        Room: AsRef<str>,
        Users: IntoIterator<Item = (User, Name)>,
        User: AsRef<str>,
        Name: AsRef<str>,
    {
        let mut index = Self::default();
        let mut stats = Stats::default();
        for (room, users) in room_scoped {
            let room = room.as_ref().trim();
            if room.is_empty() {
                stats.dropped += users.into_iter().count();
            } else {
                index.insert_room(room, users, &mut stats);
            }
        }
        index
            .rooms
            .values_mut()
            .flat_map(HashMap::values_mut)
            .for_each(|user_ids| user_ids.sort_unstable());
        stats.rooms = index.rooms.len();
        (index, stats)
    }

    fn insert_room<Users, User, Name>(&mut self, room: &str, users: Users, stats: &mut Stats)
    where
        Users: IntoIterator<Item = (User, Name)>,
        User: AsRef<str>,
        Name: AsRef<str>,
    {
        for (user, name) in users {
            let (user, name) = (user.as_ref().trim(), name.as_ref().trim());
            if user.is_empty() || name.is_empty() {
                stats.dropped += 1;
                continue;
            }
            self.rooms
                .entry(room.to_owned())
                .or_default()
                .entry(search_key(name))
                .or_default()
                .push(user.to_owned());
            stats.entries += 1;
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
