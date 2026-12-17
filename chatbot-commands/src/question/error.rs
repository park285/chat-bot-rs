use chatbot_features::usage;
use thiserror::Error as DeriveError;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("question reply requires canonical message, user and room identity")]
    IdentityRequired,
    #[error("question reply lookup deadline expired")]
    LookupExpired,
    #[error("question reply")]
    Usage(#[source] usage::Error),
}

impl Error {
    pub const fn usage(&self) -> Option<&usage::Error> {
        match self {
            Self::Usage(source) => Some(source),
            Self::IdentityRequired | Self::LookupExpired => None,
        }
    }

    pub const fn is_thread_binding_permanent(&self) -> bool {
        matches!(self, Self::Usage(usage::Error::Binding(source)) if source.is_thread_binding_permanent())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
#[error("question reply settlement failed and was logged")]
pub struct SettlementFailed;
