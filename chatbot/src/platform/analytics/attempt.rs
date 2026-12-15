use std::time::Duration;

use super::Provider;

pub trait Observer: Send + Sync {
    fn observe(&self, attempt: &Attempt);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub label: Label,
    pub number: u32,
    pub hedge: bool,
    pub ended: Ended,
    pub status: Option<u16>,
    pub headers: Option<Duration>,
    pub first_event: Option<Duration>,
    pub total: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
    pub provider: Provider,
    pub operation: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Succeeded,
    Failed,
    HeaderTimeout,
    Deadline,
    Canceled,
}

impl Ended {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::HeaderTimeout => "header_timeout",
            Self::Deadline => "deadline",
            Self::Canceled => "canceled",
        }
    }
}
