use super::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum CommandKind {
    AskUsage,
    AskUsageText,
    Ask,
    RoomId,
    UserId,
    ThreadRepliesOn,
    ThreadRepliesOff,
    AskImage,
    AskImageTip,
    DrawImage,
    DrawImageTip,
    Profile,
    ProfileTip,
    Who,
    WhoTip,
    NickSearch,
    NickSearchTip,
    DesignatedList,
    DesignatedSearch,
    Reset,
    Admin,
    Hangang,
    Emoticon,
    Stock,
    StockTip,
    ChatSummary,
    ChatVolume,
    ChatStats,
    SessionList,
    SessionLoad,
    SessionNew,
    SessionDelete,
    SessionPin,
    SessionUnpin,
    PersonaStatus,
    PersonaSet,
}

impl CommandKind {
    pub const fn is_question(self) -> bool {
        matches!(self, Self::Ask | Self::AskImage)
    }
}

impl Command<'_> {
    pub const fn kind(&self) -> CommandKind {
        match self {
            Self::AskUsage => CommandKind::AskUsage,
            Self::AskUsageText => CommandKind::AskUsageText,
            Self::Ask(_) => CommandKind::Ask,
            Self::RoomId => CommandKind::RoomId,
            Self::UserId => CommandKind::UserId,
            Self::ThreadRepliesOn => CommandKind::ThreadRepliesOn,
            Self::ThreadRepliesOff => CommandKind::ThreadRepliesOff,
            Self::AskImage(_) => CommandKind::AskImage,
            Self::AskImageTip => CommandKind::AskImageTip,
            Self::DrawImage(_) => CommandKind::DrawImage,
            Self::DrawImageTip => CommandKind::DrawImageTip,
            Self::Profile(_) => CommandKind::Profile,
            Self::ProfileTip => CommandKind::ProfileTip,
            Self::Who(_) => CommandKind::Who,
            Self::WhoTip => CommandKind::WhoTip,
            Self::NickSearch(_) => CommandKind::NickSearch,
            Self::NickSearchTip => CommandKind::NickSearchTip,
            Self::DesignatedList => CommandKind::DesignatedList,
            Self::DesignatedSearch(_) => CommandKind::DesignatedSearch,
            Self::Reset => CommandKind::Reset,
            Self::Admin(_) => CommandKind::Admin,
            Self::Hangang => CommandKind::Hangang,
            Self::Emoticon(_) => CommandKind::Emoticon,
            Self::Stock(_) => CommandKind::Stock,
            Self::StockTip => CommandKind::StockTip,
            Self::ChatSummary => CommandKind::ChatSummary,
            Self::ChatVolume => CommandKind::ChatVolume,
            Self::ChatStats(_) => CommandKind::ChatStats,
            Self::SessionList => CommandKind::SessionList,
            Self::SessionLoad(_) => CommandKind::SessionLoad,
            Self::SessionNew => CommandKind::SessionNew,
            Self::SessionDelete(_) => CommandKind::SessionDelete,
            Self::SessionPin(_) => CommandKind::SessionPin,
            Self::SessionUnpin(_) => CommandKind::SessionUnpin,
            Self::PersonaStatus => CommandKind::PersonaStatus,
            Self::PersonaSet(_) => CommandKind::PersonaSet,
        }
    }
}
