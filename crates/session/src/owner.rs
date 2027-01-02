#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionOwner<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
}

impl<'a> SessionOwner<'a> {
    pub const fn new(room_id: &'a str, user_id: &'a str) -> Self {
        Self { room_id, user_id }
    }

    pub(super) fn trimmed(self) -> [String; 2] {
        [self.room_id, self.user_id].map(|part| part.trim().to_owned())
    }

    pub(crate) fn owned(self) -> [String; 2] {
        [self.room_id, self.user_id].map(str::to_owned)
    }
}
