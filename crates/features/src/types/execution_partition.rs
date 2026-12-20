#[cfg(test)]
mod tests;

use std::fmt;

const SEPARATOR: char = '\u{1f}';
const FALLBACK_PREFIX: &str = "room-thread";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExecutionLane {
    Standard,
    Draw,
}

impl ExecutionLane {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Draw => "draw",
        }
    }
}

impl fmt::Display for ExecutionLane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExecutionPartitionKey(Scope);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Scope {
    User {
        identity: String,
        lane: ExecutionLane,
    },
    RoomThread {
        room: String,
        thread: Option<String>,
    },
}

impl fmt::Display for ExecutionPartitionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Scope::User { identity, lane } => write!(f, "{identity}{SEPARATOR}{lane}"),
            Scope::RoomThread { room, thread: None } => {
                write!(f, "{FALLBACK_PREFIX}{SEPARATOR}{room}")
            }
            Scope::RoomThread {
                room,
                thread: Some(thread),
            } => write!(f, "{FALLBACK_PREFIX}{SEPARATOR}{room}{SEPARATOR}{thread}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExecutionPartition {
    key: ExecutionPartitionKey,
    lane: ExecutionLane,
}

impl ExecutionPartition {
    pub fn resolve(user_id: &str, room: &str, thread_id: &str, lane: ExecutionLane) -> Self {
        let identity = user_id.trim();
        let scope = if identity.is_empty() {
            let room = room.trim();
            let thread = thread_id.trim();
            Scope::RoomThread {
                room: room.to_owned(),
                thread: (!room.is_empty() && !thread.is_empty()).then(|| thread.to_owned()),
            }
        } else {
            Scope::User {
                identity: identity.to_owned(),
                lane,
            }
        };
        Self {
            key: ExecutionPartitionKey(scope),
            lane,
        }
    }

    pub const fn lane(&self) -> ExecutionLane {
        self.lane
    }

    pub fn identity(&self) -> Option<&str> {
        match &self.key.0 {
            Scope::User { identity, .. } => Some(identity),
            Scope::RoomThread { .. } => None,
        }
    }

    pub const fn is_fallback(&self) -> bool {
        matches!(self.key.0, Scope::RoomThread { .. })
    }

    pub const fn paid_work_key(&self) -> &ExecutionPartitionKey {
        &self.key
    }

    pub fn ordering_partition_key(&self) -> String {
        self.key.to_string()
    }
}
