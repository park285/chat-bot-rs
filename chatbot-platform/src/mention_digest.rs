use std::fmt;
use std::str::FromStr;

use sqlitedb::rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use thiserror::Error;

macro_rules! labels {
    ($name:ident { $($variant:ident => $label:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $label),+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = UnknownLabel;

            fn from_str(raw: &str) -> Result<Self, UnknownLabel> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|label| label.as_str() == raw)
                    .ok_or_else(|| UnknownLabel(raw.to_owned()))
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("unknown mention inbox label {0:?}")]
pub struct UnknownLabel(pub String);

labels!(ItemState {
    Pending => "pending",
    Claimed => "claimed",
    Delivered => "delivered",
    Ignored => "ignored",
});

labels!(ClaimState {
    Preparing => "preparing",
    Ready => "ready",
    Delivered => "delivered",
    Failed => "failed",
});

labels!(Resolution {
    RecentReturn => "recent_return",
    Expired => "expired",
    Delivered => "delivered",
    PermanentFailure => "permanent_failure",
});

labels!(RecordResult {
    Stored => "stored",
    Duplicate => "duplicate",
    Skipped => "skipped",
});

labels!(ClaimResult {
    Created => "created",
    ActiveExists => "active_exists",
    Empty => "empty",
});

labels!(SendResult {
    Success => "success",
    Retryable => "retryable",
    Permanent => "permanent",
});

labels!(PolicyPhase {
    Admission => "admission",
    Delivery => "delivery",
});

labels!(PolicyScope {
    Global => "global",
    Room => "room",
    User => "user",
});

pub const MAX_CLAIM_ITEMS: usize = 50;

pub trait AdmissionMetrics: Send + Sync {
    fn observe_mention_inbox_record(&self, result: RecordResult, count: usize);

    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize);

    fn observe_mention_digest_claim(&self, result: ClaimResult);

    fn observe_mention_inbox_policy_block(
        &self,
        phase: PolicyPhase,
        scope: PolicyScope,
        count: usize,
    );
}

pub trait RepositoryMetrics: Send + Sync {
    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize);

    fn set_mention_digest_pending(&self, count: usize);
}

pub trait DeliveryMetrics: Send + Sync {
    fn observe_mention_digest_send(&self, result: SendResult);

    fn observe_mention_digest_items(&self, count: usize);

    fn observe_mention_inbox_policy_block(
        &self,
        phase: PolicyPhase,
        scope: PolicyScope,
        count: usize,
    );
}

macro_rules! read_labels {
    ($($name:ident),+) => {
        $(
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value
                    .as_str()?
                    .parse()
                    .map_err(|error: UnknownLabel| FromSqlError::Other(Box::new(error)))
            }
        }
        )+
    };
}

read_labels!(
    ItemState,
    ClaimState,
    Resolution,
    RecordResult,
    ClaimResult,
    SendResult,
    PolicyPhase,
    PolicyScope
);
