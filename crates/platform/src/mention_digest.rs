#[cfg(feature = "sqlite")]
use sqlitedb::rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use thiserror::Error;

macro_rules! labels {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash,
            strum::Display, strum::EnumString, strum::IntoStaticStr,
        )]
        #[strum(
            const_into_str,
            serialize_all = "snake_case",
            parse_err_ty = UnknownLabel,
            parse_err_fn = UnknownLabel::new
        )]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];
        }

        #[cfg(feature = "sqlite")]
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value
                    .as_str()?
                    .parse()
                    .map_err(|error: UnknownLabel| FromSqlError::Other(Box::new(error)))
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("unknown mention inbox label {0:?}")]
pub struct UnknownLabel(pub String);

impl UnknownLabel {
    fn new(raw: &str) -> Self {
        Self(raw.to_owned())
    }
}

labels!(ItemState {
    Pending,
    Claimed,
    Delivered,
    Ignored,
});

labels!(ClaimState {
    Preparing,
    Ready,
    Delivered,
    Failed,
});

labels!(Resolution {
    RecentReturn,
    Expired,
    Delivered,
    PermanentFailure,
});

labels!(RecordResult {
    Stored,
    Duplicate,
    Skipped,
});

labels!(ClaimResult {
    Created,
    ActiveExists,
    Empty,
});

labels!(SendResult {
    Success,
    Retryable,
    Permanent,
});

labels!(PolicyPhase {
    Admission,
    Delivery,
});

labels!(PolicyScope { Global, Room, User });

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
