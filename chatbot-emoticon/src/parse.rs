mod admin;
mod emoticon;
mod kind;
mod question;
mod session;
#[cfg(test)]
mod tests;

use iris_client::webhook::Message;

use chatbot_features::types::{ExecutionLane, ExecutionPartition};

pub use admin::{AdminAction, AdminCommand};
pub use emoticon::EmoticonCommand;
pub use kind::CommandKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    AskUsage,
    AskUsageText,
    Ask(&'a str),
    RoomId,
    UserId,
    ThreadRepliesOn,
    ThreadRepliesOff,
    AskImage(&'a str),
    AskImageTip,
    DrawImage(&'a str),
    DrawImageTip,
    Profile(&'a str),
    ProfileTip,
    Who(&'a str),
    WhoTip,
    NickSearch(&'a str),
    NickSearchTip,
    DesignatedList,
    DesignatedSearch(&'a str),
    Reset,
    Admin(AdminCommand<'a>),
    Hangang,
    Emoticon(EmoticonCommand<'a>),
    Stock(&'a str),
    StockTip,
    ChatSummary,
    ChatVolume,
    ChatStats(&'a str),
    SessionList,
    SessionLoad(&'a str),
    SessionNew,
    SessionDelete(&'a str),
    SessionPin(&'a str),
    SessionUnpin(&'a str),
    PersonaStatus,
    PersonaSet(&'a str),
}

impl<'a> Command<'a> {
    pub fn parse(raw: &'a str) -> Option<Self> {
        let (word, rest) = split_word(raw);
        match word {
            "!룸아이디" => when_blank(rest, Self::RoomId),
            "!내아이디" => when_blank(rest, Self::UserId),
            "!그림" => Some(prompt_or(rest, Self::DrawImage, Self::DrawImageTip)),
            "!프로필" => Some(prompt_or(rest, Self::Profile, Self::ProfileTip)),
            "!누구" => Some(prompt_or(rest, Self::Who, Self::WhoTip)),
            "!닉검색" => Some(prompt_or(rest, Self::NickSearch, Self::NickSearchTip)),
            "!고정닉" => Some(prompt_or(
                rest,
                Self::DesignatedSearch,
                Self::DesignatedList,
            )),
            "!세션" => session::parse(rest),
            "!질문" => Some(question::parse(rest)),
            "!도움" => help(rest),
            "!리셋" => when_blank(rest, Self::Reset),
            "!한강" => Some(Self::Hangang),
            "!팩콘" => Some(Self::Emoticon(EmoticonCommand::packcon(rest))),
            "!주식" => Some(prompt_or(rest, Self::Stock, Self::StockTip)),
            "!요약" => when_blank(rest, Self::ChatSummary),
            "!채팅량" => when_blank(rest, Self::ChatVolume),
            "!채팅" => Some(Self::ChatStats(rest.trim())),
            "!관리자" => Some(Self::Admin(AdminCommand::parse(rest))),
            _ => None,
        }
    }

    pub const fn prompt(&self) -> Option<&'a str> {
        match self {
            Self::Ask(prompt)
            | Self::AskImage(prompt)
            | Self::DrawImage(prompt)
            | Self::Profile(prompt)
            | Self::Who(prompt)
            | Self::NickSearch(prompt)
            | Self::DesignatedSearch(prompt)
            | Self::Stock(prompt)
            | Self::ChatStats(prompt)
            | Self::SessionLoad(prompt)
            | Self::SessionDelete(prompt)
            | Self::SessionPin(prompt)
            | Self::SessionUnpin(prompt)
            | Self::PersonaSet(prompt) => Some(prompt),
            _ => None,
        }
    }
}

pub fn is_draw_work(raw: &str) -> bool {
    matches!(Command::parse(raw), Some(Command::DrawImage(_)))
}

pub fn execution_lane(raw: &str) -> ExecutionLane {
    if is_draw_work(raw) {
        ExecutionLane::Draw
    } else {
        ExecutionLane::Standard
    }
}

pub fn webhook_execution_partition(message: &Message) -> ExecutionPartition {
    ExecutionPartition::resolve(
        &message.json.user_id,
        &message.room,
        message.json.thread_id.as_deref().unwrap_or_default(),
        execution_lane(&message.msg),
    )
}

pub fn ordering_partition_key(message: &Message) -> Option<String> {
    Some(webhook_execution_partition(message).ordering_partition_key())
}

fn help(rest: &str) -> Option<Command<'static>> {
    match rest.trim() {
        "" | "질문" => Some(Command::AskUsage),
        "질문 텍스트" => Some(Command::AskUsageText),
        _ => None,
    }
}

fn split_word(text: &str) -> (&str, &str) {
    text.find(char::is_whitespace)
        .map_or((text, ""), |end| text.split_at(end))
}

fn command_rest<'a>(text: &'a str, command: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(command)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

fn when_blank<'a>(rest: &str, command: Command<'a>) -> Option<Command<'a>> {
    rest.trim().is_empty().then_some(command)
}

fn prompt_or<'a>(
    rest: &'a str,
    with_prompt: fn(&'a str) -> Command<'a>,
    blank: Command<'a>,
) -> Command<'a> {
    let prompt = rest.trim();
    if prompt.is_empty() {
        blank
    } else {
        with_prompt(prompt)
    }
}
