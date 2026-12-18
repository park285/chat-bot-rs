pub mod parse;
use chatbot_platform::errorchain::Chain;
mod cache;
mod catalog;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
pub mod import;
mod manifest;
mod ratelimit;
mod reply;
mod respond;
mod root;
mod store;
mod summary;
#[cfg(test)]
mod tests;
mod transcode;

use std::fmt;
use std::time::Duration;

pub use cache::StatsSnapshot;
pub use catalog::{is_reserved, normalize_token};
pub use import::{
    PreparedPack, SyncReport, SyncStatus, delete_pack, is_safe_pack_name, sync_dir, sync_pack,
};
pub use ratelimit::{Admission, DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW, RateLimiter};
pub use reply::{
    fold_for_see_more, format_catalog, format_category, format_rate_limited, format_unknown,
    sanitize_query,
};
pub use respond::{Emoticons, Request, Response, TextReply, Warmup};
pub use store::{SelectedImage, Selection, Settings, Store, StoredDelivery};
pub use summary::{CatalogSummary, CategorySummary, KeySummary};

pub const PACK_PACKCON: &str = "packcon";
pub const DEFAULT_STAT_CHECK_INTERVAL: Duration = Duration::from_secs(2);
pub const DEFAULT_MAX_CACHE_BYTES: usize = 32 << 20;
pub const DEFAULT_MAX_CACHE_ENTRIES: usize = 512;
pub const MAX_IMAGE_BYTES: u64 = 10 << 20;
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;
pub const MAX_MANIFEST_ITEMS: usize = 4096;
pub const MAX_MANIFEST_CATEGORIES: usize = 256;

pub use chatbot_observability::emoticon::Observer;
pub use chatbot_observability::labels::{CachePath, Eviction, LoadOutcome, Lookup};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    PackNotFound(String),
    NotFound,
    MissingBlob,
    InvalidManifest(String),
    Io(String),
    Storage(String),
    Interrupted,
}

impl Error {
    fn io(context: &str, error: &std::io::Error) -> Self {
        Self::Io(format!("{context}: {error}", error = Chain(error)))
    }
}

impl From<sqlitedb::Error> for Error {
    fn from(error: sqlitedb::Error) -> Self {
        Self::Storage(format!("statedb: {error}", error = Chain(&error)))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackNotFound(pack) => write!(formatter, "emoticon pack not found: {pack}"),
            Self::NotFound => formatter.write_str("emoticon entry not found"),
            Self::MissingBlob => formatter.write_str("emoticon blob missing"),
            Self::InvalidManifest(detail) => {
                write!(formatter, "emoticon manifest is invalid: {detail}")
            }
            Self::Io(detail) | Self::Storage(detail) => formatter.write_str(detail),
            Self::Interrupted => formatter.write_str("emoticon warmup interrupted"),
        }
    }
}

impl std::error::Error for Error {}
