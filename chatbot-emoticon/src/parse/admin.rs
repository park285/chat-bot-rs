use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdminAction {
    Usage,
    Status,
    Audit,
    Session,
    SessionReset,
}

impl AdminAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Status => "status",
            Self::Audit => "audit",
            Self::Session => "session",
            Self::SessionReset => "session_reset",
        }
    }

    fn from_word(word: &str) -> Self {
        match word {
            "상태" => Self::Status,
            "감사" => Self::Audit,
            "세션" => Self::Session,
            "세션리셋" | "세션초기화" => Self::SessionReset,
            _ => Self::Usage,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminCommand<'a> {
    pub action: AdminAction,
    pub options: BTreeMap<&'a str, &'a str>,
    pub positionals: Vec<&'a str>,
}

impl<'a> AdminCommand<'a> {
    pub(super) fn parse(rest: &'a str) -> Self {
        let mut tokens = rest.split_whitespace();
        let mut command = Self {
            action: tokens
                .next()
                .map_or(AdminAction::Usage, AdminAction::from_word),
            options: BTreeMap::new(),
            positionals: Vec::new(),
        };
        for token in tokens {
            match token.split_once('=') {
                Some((key, value)) if !key.is_empty() && !value.is_empty() => {
                    command.options.insert(key, value);
                }
                _ => command.positionals.push(token),
            }
        }
        command
    }
}
