#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr, strum::EnumString)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum ReplyState {
    Staged,
    Delivered,
    Blocked,
    Finalized,
    Canceled,
}

impl ReplyState {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Blocked | Self::Finalized | Self::Canceled)
    }
}
