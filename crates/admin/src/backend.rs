use std::fmt;
use std::future::Future;

use chatbot_observability::analytics::{ReadError, Repository, Snapshot, Window};
use chatbot_observability::health::StatusSource;
use chatbot_platform::identity::{RoomId, ThreadId, UserId};
use chatbot_session::Session;

use super::audit::{self, AuditLog, ListOptions, ListPage};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub room_id: RoomId,
    pub thread_id: Option<ThreadId>,
    pub user_id: UserId,
}

impl Target {
    pub fn parse(room_id: &str, thread_id: &str, user_id: &str) -> Option<Self> {
        Some(Self {
            room_id: RoomId::parse(room_id)?,
            thread_id: ThreadId::parse(thread_id),
            user_id: UserId::parse(user_id)?,
        })
    }

    pub fn thread_id_str(&self) -> &str {
        self.thread_id.as_ref().map_or("", ThreadId::as_str)
    }
}

#[derive(Debug)]
pub enum TargetError {
    Busy,
    Audit(Box<dyn std::error::Error + Send + Sync>),
    Failed(Box<dyn std::error::Error + Send + Sync>),
}

impl fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Busy => "session target busy",
            Self::Failed(_) => "session target unavailable",
            Self::Audit(_) => "session reset audit unavailable",
        })
    }
}

impl std::error::Error for TargetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Busy => None,
            Self::Failed(source) | Self::Audit(source) => Some(&**source),
        }
    }
}

pub trait SessionTargets: Send + Sync {
    fn load_session_target(
        &self,
        target: &Target,
    ) -> impl Future<Output = Result<Option<Session>, TargetError>> + Send;

    fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), TargetError>> + Send;
}

pub trait AuditTrail: Send + Sync {
    fn append_audit(
        &self,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), audit::Error>> + Send;

    fn list_audit(
        &self,
        options: ListOptions,
    ) -> impl Future<Output = Result<ListPage, audit::Error>> + Send;
}

impl AuditTrail for AuditLog {
    fn append_audit(
        &self,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), audit::Error>> + Send {
        self.append(event)
    }

    fn list_audit(
        &self,
        options: ListOptions,
    ) -> impl Future<Output = Result<ListPage, audit::Error>> + Send {
        self.list(options)
    }
}

pub trait AnalyticsSource: Send + Sync {
    fn read_analytics(
        &self,
        window: Window,
    ) -> impl Future<Output = Result<Snapshot, ReadError>> + Send;
}

impl AnalyticsSource for Repository {
    fn read_analytics(
        &self,
        window: Window,
    ) -> impl Future<Output = Result<Snapshot, ReadError>> + Send {
        self.read(window)
    }
}

pub trait Backend: StatusSource + SessionTargets + AuditTrail + AnalyticsSource {}

impl<T> Backend for T where T: StatusSource + SessionTargets + AuditTrail + AnalyticsSource {}
