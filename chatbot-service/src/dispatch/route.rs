use chatbot_features::parse::{AdminCommand, Command, EmoticonCommand};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionRoute {
    Ask,
    Usage { text_only: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreRoute<'a> {
    RoomId,
    UserId,
    ThreadReplies(bool),
    PersonaStatus,
    PersonaSet(&'a str),
    Hangang,
    Emoticon(EmoticonCommand<'a>),
    Stock(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRoute {
    Ask,
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawRoute<'a> {
    Create(&'a str),
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileRoute<'a> {
    Profile(&'a str),
    ProfileUsage,
    Who(&'a str),
    WhoUsage,
    NickSearch(&'a str),
    NickSearchUsage,
    DesignatedList,
    DesignatedSearch(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionRoute<'a> {
    Reset,
    List,
    Load(&'a str),
    New,
    Delete(&'a str),
    Pin(&'a str),
    Unpin(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRoute<'a> {
    Summary,
    Volume,
    Stats(&'a str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route<'a> {
    Question(QuestionRoute),
    Core(CoreRoute<'a>),
    Image(ImageRoute),
    Draw(DrawRoute<'a>),
    Profile(ProfileRoute<'a>),
    Session(SessionRoute<'a>),
    Chat(ChatRoute<'a>),
    Admin(AdminCommand<'a>),
}

impl<'a> Route<'a> {
    pub fn of(command: Command<'a>) -> Option<Self> {
        Some(match command {
            Command::Ask(_) => Self::Question(QuestionRoute::Ask),
            Command::AskUsage => Self::Question(QuestionRoute::Usage { text_only: false }),
            Command::AskUsageText => Self::Question(QuestionRoute::Usage { text_only: true }),
            Command::AskImage(_) => Self::Image(ImageRoute::Ask),
            Command::AskImageTip => Self::Image(ImageRoute::Usage),
            Command::DrawImage(prompt) => Self::Draw(DrawRoute::Create(prompt)),
            Command::DrawImageTip => Self::Draw(DrawRoute::Usage),
            Command::Admin(admin) => Self::Admin(admin),
            Command::ChatSummary => Self::Chat(ChatRoute::Summary),
            Command::ChatVolume => Self::Chat(ChatRoute::Volume),
            Command::ChatStats(prompt) => Self::Chat(ChatRoute::Stats(prompt)),
            other => return Self::core(other).or_else(Self::named).ok(),
        })
    }

    fn core(command: Command<'a>) -> Result<Self, Command<'a>> {
        Ok(Self::Core(match command {
            Command::RoomId => CoreRoute::RoomId,
            Command::UserId => CoreRoute::UserId,
            Command::ThreadRepliesOn => CoreRoute::ThreadReplies(true),
            Command::ThreadRepliesOff => CoreRoute::ThreadReplies(false),
            Command::PersonaStatus => CoreRoute::PersonaStatus,
            Command::PersonaSet(prompt) => CoreRoute::PersonaSet(prompt),
            Command::Hangang => CoreRoute::Hangang,
            Command::Emoticon(command) => CoreRoute::Emoticon(command),
            Command::Stock(prompt) => CoreRoute::Stock(prompt),
            Command::StockTip => CoreRoute::Stock(""),
            other => return Err(other),
        }))
    }

    fn named(command: Command<'a>) -> Result<Self, Command<'a>> {
        Ok(match command {
            Command::Profile(prompt) => Self::Profile(ProfileRoute::Profile(prompt)),
            Command::ProfileTip => Self::Profile(ProfileRoute::ProfileUsage),
            Command::Who(prompt) => Self::Profile(ProfileRoute::Who(prompt)),
            Command::WhoTip => Self::Profile(ProfileRoute::WhoUsage),
            Command::NickSearch(prompt) => Self::Profile(ProfileRoute::NickSearch(prompt)),
            Command::NickSearchTip => Self::Profile(ProfileRoute::NickSearchUsage),
            Command::DesignatedList => Self::Profile(ProfileRoute::DesignatedList),
            Command::DesignatedSearch(prompt) => {
                Self::Profile(ProfileRoute::DesignatedSearch(prompt))
            }
            Command::Reset => Self::Session(SessionRoute::Reset),
            Command::SessionList => Self::Session(SessionRoute::List),
            Command::SessionLoad(prompt) => Self::Session(SessionRoute::Load(prompt)),
            Command::SessionNew => Self::Session(SessionRoute::New),
            Command::SessionDelete(prompt) => Self::Session(SessionRoute::Delete(prompt)),
            Command::SessionPin(prompt) => Self::Session(SessionRoute::Pin(prompt)),
            Command::SessionUnpin(prompt) => Self::Session(SessionRoute::Unpin(prompt)),
            other => return Err(other),
        })
    }
}
