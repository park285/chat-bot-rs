use std::fmt;

use chatbot_admin::TargetError;
use chatbot_admin::audit;
use chatbot_emoticon::parse::AdminAction;
use chatbot_platform::errorchain::Chain;
use chatbot_session::messages::Catalog;

#[derive(Debug)]
pub(super) enum Failure {
    Invalid(&'static str),
    UserRequired,
    Forbidden,
    AuditList(audit::Error),
    SessionLoad(TargetError),
    SessionReset(TargetError),
}

impl Failure {
    pub(super) fn reply(&self, action: AdminAction, messages: &Catalog, room: &str) -> String {
        let detail = match self {
            Self::Invalid(reason) => format!("{reason}\n{}", invalid(messages, room)),
            Self::Forbidden => messages.get_in(room, "bot.admin.errors.forbidden", &[]),
            _ => self.detail(),
        };
        format!("admin {} command: {detail}", action.into_str())
    }

    pub(super) fn detail(&self) -> String {
        match self {
            Self::AuditList(cause @ audit::Error::InvalidCursor(_)) => {
                format!("{self}: {}", Chain(cause))
            }
            Self::AuditList(cause) => format!("{self}: {cause}"),
            Self::SessionLoad(cause) | Self::SessionReset(cause) => format!("{self}: {cause}"),
            Self::Invalid(_) | Self::UserRequired | Self::Forbidden => self.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => formatter.write_str(reason),
            Self::UserRequired => formatter.write_str("userId is required"),
            Self::Forbidden => formatter.write_str("forbidden"),
            Self::AuditList(_) => formatter.write_str("감사 로그 조회 실패"),
            Self::SessionLoad(_) => formatter.write_str("세션 조회 실패"),
            Self::SessionReset(_) => formatter.write_str("세션 리셋 실패"),
        }
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AuditList(source) => Some(source),
            Self::SessionLoad(source) | Self::SessionReset(source) => Some(source),
            Self::Invalid(_) | Self::UserRequired | Self::Forbidden => None,
        }
    }
}

pub(super) fn usage(messages: &Catalog, room: &str) -> String {
    messages.get_in(room, "bot.admin.usage", &[])
}

fn invalid(messages: &Catalog, room: &str) -> String {
    let usage = usage(messages, room);
    messages.get_in(room, "bot.admin.errors.invalid", &[("usage", &usage)])
}
