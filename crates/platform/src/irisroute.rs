#[cfg(feature = "iris")]
use iris_client::webhook::OPEN_CHAT_ROOM_TYPE_PREFIX;

#[cfg(test)]
mod tests;

pub const PRIMARY: &str = "chatbotrs";
pub const OBSERVER: &str = "chatbotrs-observer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Primary,
    Observer,
}

impl Role {
    pub fn classify(route: &str) -> Option<Self> {
        match route.trim() {
            "" | PRIMARY => Some(Self::Primary),
            OBSERVER => Some(Self::Observer),
            _ => None,
        }
    }
}

#[cfg(feature = "iris")]
pub fn is_open_chat(room_type: &str, room_link_id: Option<&str>) -> bool {
    let open_room_type =
        room_type.trim().chars().next().is_some_and(|first| {
            OPEN_CHAT_ROOM_TYPE_PREFIX.starts_with(first.to_ascii_uppercase())
        });
    open_room_type || room_link_id.is_some_and(|link| !link.trim().is_empty())
}
