use std::error::Error;
use std::{fmt, io};

use chatbot_observability::health::ProbeError;
use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::webhook_inbox;
use thiserror::Error as DeriveError;

use super::close::CloseError;

pub(super) type FormatCause = fn(&dyn fmt::Display, &mut fmt::Formatter<'_>) -> fmt::Result;

#[derive(Debug, DeriveError)]
pub enum StartFailure {
    #[error("create durable webhook inbox repository")]
    InboxRepository(#[source] webhook_inbox::Error),
    #[error("create durable webhook inbox runtime")]
    InboxRuntime(#[source] chatbot_inbox::StartError),
    #[error("create iris webhook handler")]
    WebhookHandler(#[source] iris_client::Error),
    #[error("register webhook inbox worker")]
    RegisterWorker(#[source] workercontract::Error),
    #[error("seal stack worker registry")]
    SealRegistry(#[source] workercontract::Error),
}

#[derive(Debug)]
pub enum CleanupFailure {
    Inbox(chatbot_inbox::CloseError),
    Drain {
        name: &'static str,
        error: ProbeError,
    },
}

impl fmt::Display for CleanupFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inbox(error) => write!(formatter, "{}", Chain(error)),
            Self::Drain { name, error } => {
                write!(formatter, "close {name}: {}", Chain(error.as_ref()))
            }
        }
    }
}

impl Error for CleanupFailure {}

#[derive(Debug)]
pub struct StartError {
    failure: Box<StartFailure>,
    cleanup: Vec<CleanupFailure>,
}

impl StartError {
    pub(super) fn new(failure: StartFailure) -> Self {
        Self {
            failure: Box::new(failure),
            cleanup: Vec::new(),
        }
    }

    pub(super) fn cleanup(&mut self, failure: CleanupFailure) {
        self.cleanup.push(failure);
    }

    pub(crate) fn fmt_causes(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        cause: FormatCause,
    ) -> fmt::Result {
        cause(&Chain(self.failure.as_ref()), formatter)?;
        for failure in &self.cleanup {
            formatter.write_str("; ")?;
            cause(failure, formatter)?;
        }
        Ok(())
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_causes(formatter, |cause, f| cause.fmt(f))
    }
}

impl Error for StartError {}

#[derive(Debug, DeriveError)]
pub enum BindError {
    #[error("create h3 server")]
    H3Address(#[source] io::Error),
    #[error("create h3 server")]
    H3Server(#[source] iris_h3::Error),
    #[error("create h3 server")]
    H3LocalAddress(#[source] iris_h3::Error),
    #[error("listen metrics server {listen}")]
    Metrics {
        listen: String,
        #[source]
        error: io::Error,
    },
    #[error("listen metrics server")]
    MetricsLocalAddress(#[source] io::Error),
}

#[derive(Debug)]
pub enum RunFailure {
    Bind(BindError),
    IngressStopped,
    WarmerStopped,
    InboxFailed(String),
}

impl fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bind(error) => write!(formatter, "{}", Chain(error)),
            Self::IngressStopped => {
                formatter.write_str("h3 ingress server stopped accepting connections")
            }
            Self::WarmerStopped => formatter.write_str("required loop exited: ready_cache_warmer"),
            Self::InboxFailed(reason) => write!(formatter, "durable inbox failed: {reason}"),
        }
    }
}

impl Error for RunFailure {}

#[derive(Debug)]
pub struct RunError {
    failure: Option<RunFailure>,
    close: Option<CloseError>,
}

impl RunError {
    pub(super) fn check(
        failure: Option<RunFailure>,
        close: Option<CloseError>,
    ) -> Result<(), Self> {
        if failure.is_none() && close.is_none() {
            Ok(())
        } else {
            Err(Self { failure, close })
        }
    }

    pub(super) const fn failed(failure: RunFailure, close: Option<CloseError>) -> Self {
        Self {
            failure: Some(failure),
            close,
        }
    }

    pub const fn failure(&self) -> Option<&RunFailure> {
        self.failure.as_ref()
    }

    pub const fn close(&self) -> Option<&CloseError> {
        self.close.as_ref()
    }

    pub(crate) fn fmt_causes(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        cause: FormatCause,
    ) -> fmt::Result {
        if let Some(failure) = &self.failure {
            cause(failure, formatter)?;
        }
        if let Some(close) = &self.close {
            formatter.write_str(if self.failure.is_some() {
                "; close app after runtime failure: "
            } else {
                "close app after run: "
            })?;
            close.fmt_causes(formatter, cause)?;
        } else if self.failure.is_none() {
            formatter.write_str("app run failed")?;
        }
        Ok(())
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_causes(formatter, |cause, f| cause.fmt(f))
    }
}

impl Error for RunError {}
