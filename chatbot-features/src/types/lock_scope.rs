use std::fmt;
use std::time::Duration;

use super::MessageContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockScope {
    Ask,
    Image,
    Draw,
    Summary,
    Session,
}

impl LockScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Image => "image",
            Self::Draw => "draw",
            Self::Summary => "summary",
            Self::Session => "session",
        }
    }
}

impl fmt::Display for LockScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub trait Locker: Sync {
    type Guard: Send + 'static;

    fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        ttl: Duration,
    ) -> impl Future<Output = Option<Self::Guard>> + Send;
}
