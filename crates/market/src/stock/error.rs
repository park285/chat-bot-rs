use std::fmt;
use std::sync::Arc;
use tokio::task::JoinError;

use thiserror::Error;
use time::OffsetDateTime;

use super::decimal::DecimalError;
use super::market_state::SessionError;
use super::snapshot_model::InvalidSnapshot;
use super::{data::Resolution, limits::MAX_CATALOG_ENTRIES};
use crate::market::Market;
use std::error::Error as StdError;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("load stock card fonts: font data is invalid")]
    Font,
    #[error("allocate stock card canvas")]
    Canvas,
    #[error("encode summary card PNG")]
    Encode(#[source] Box<dyn StdError + Send + Sync>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum QueryError {
    #[error("stock query is empty")]
    Empty,
    #[error("stock query is too long")]
    TooLong,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("stock name is ambiguous: {query:?} ({total} candidates)")]
pub struct AmbiguousError {
    pub query: String,
    pub candidates: Vec<Resolution>,
    pub total: usize,
}

#[derive(Debug)]
pub enum CatalogFailure {
    Provider(DataError),
    TooLarge,
    Build(JoinError),
}

#[derive(Debug)]
pub struct CatalogError {
    pub market: Market,
    pub failure: CatalogFailure,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "refresh stock catalog: load {} stock catalog",
            self.market
        )?;
        match &self.failure {
            CatalogFailure::Provider(_) => Ok(()),
            CatalogFailure::TooLarge => {
                write!(formatter, ": catalog exceeds {MAX_CATALOG_ENTRIES} entries")
            }
            CatalogFailure::Build(_) => formatter.write_str(": build catalog index"),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.failure {
            CatalogFailure::Provider(error) => Some(error),
            CatalogFailure::Build(error) => Some(error),
            CatalogFailure::TooLarge => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ResolveError {
    Query(QueryError),
    NotFound,
    Ambiguous(AmbiguousError),
    Catalog(Arc<CatalogError>),
    Search(Arc<JoinError>),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Query(_) => formatter.write_str("validate stock query"),
            Self::NotFound => formatter.write_str("stock is not found"),
            Self::Ambiguous(error) => error.fmt(formatter),
            Self::Catalog(_) => formatter.write_str("resolve from stock catalog"),
            Self::Search(_) => formatter.write_str("search stock catalog"),
        }
    }
}

impl std::error::Error for ResolveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Query(error) => Some(error),
            Self::Catalog(error) => Some(error.as_ref()),
            Self::Search(error) => Some(error.as_ref()),
            Self::NotFound | Self::Ambiguous(_) => None,
        }
    }
}

#[derive(Debug, Error)]
#[error("{source}")]
pub struct DataError {
    pub failure: Failure<'static>,
    #[source]
    pub source: Box<dyn std::error::Error + Send + Sync>,
}

#[derive(Debug, Error)]
pub enum CandleError {
    #[error("fetch daily candles")]
    Provider(#[source] DataError),
    #[error("validate daily candle: candle currency differs from stock currency")]
    CurrencyMismatch,
    #[error("validate daily candle: parse candle {0}")]
    Decimal(&'static str, #[source] DecimalError),
    #[error("validate daily candle: candle volume is negative")]
    NegativeVolume,
    #[error("validate daily candle: candle OHLC relation is invalid")]
    InvalidRange,
    #[error("conflicting candle at {0}")]
    Conflict(OffsetDateTime),
    #[error("candle pagination did not advance")]
    NotAdvancing,
    #[error("candle pagination limit reached before history completed")]
    PageLimit,
    #[error("stock data is insufficient: no daily candles")]
    Insufficient,
}

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("resolve stock query")]
    Resolve(#[source] ResolveError),
    #[error("load stock details")]
    Stock(#[source] DataError),
    #[error("load stock details: stock is not found")]
    StockMissing,
    #[error("load current stock price")]
    Price(#[source] DataError),
    #[error("load current stock price: current price is missing")]
    PriceMissing,
    #[error("stock and price currencies differ")]
    CurrencyMismatch,
    #[error("unsupported stock currency {0:?}")]
    UnsupportedCurrency(String),
    #[error("price timestamp is missing")]
    PriceTimestampMissing,
    #[error("parse {0}")]
    Decimal(&'static str, #[source] DecimalError),
    #[error("shares outstanding is negative")]
    NegativeShares,
    #[error("load stock candle history")]
    Candles(#[source] CandleError),
    #[error("load stock market state: unsupported stock market {0:?}")]
    UnsupportedMarket(String),
    #[error("load stock market state")]
    Calendar(#[source] DataError),
    #[error("load stock market state")]
    Session(#[source] SessionError),
    #[error("validate stock snapshot")]
    Invalid(#[source] InvalidSnapshot),
}

impl SnapshotError {
    pub const fn provider_error(&self) -> Option<&DataError> {
        match self {
            Self::Stock(error)
            | Self::Price(error)
            | Self::Calendar(error)
            | Self::Candles(CandleError::Provider(error)) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum GenerateError {
    #[error("build stock snapshot")]
    Snapshot(#[source] SnapshotError),
    #[error("render stock cards")]
    Render(#[source] RenderError),
    #[error("render stock cards")]
    RenderTask(#[source] JoinError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure<'a> {
    NotFound,
    InsufficientData,
    Ambiguous(&'a AmbiguousError),
    AccessBlocked,
    RateLimited,
    BadRequest,
    Unauthorized,
    ProviderNotFound,
    ProviderError,
    Unavailable,
}

impl Failure<'_> {
    pub const fn class(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InsufficientData => "insufficient_data",
            Self::Ambiguous(_) => "ambiguous",
            Self::AccessBlocked => "ip_forbidden",
            Self::RateLimited => "rate_limited",
            Self::BadRequest => "provider_bad_request",
            Self::Unauthorized => "provider_unauthorized",
            Self::ProviderNotFound => "provider_not_found",
            Self::ProviderError => "provider_provider_error",
            Self::Unavailable => "provider_unavailable",
        }
    }

    pub const fn message_key(self) -> &'static str {
        match self {
            Self::NotFound => "bot.stock.not_found",
            Self::InsufficientData => "bot.stock.insufficient_data",
            Self::Ambiguous(_) => "bot.stock.ambiguous",
            Self::AccessBlocked => "bot.stock.ip_forbidden",
            Self::RateLimited => "bot.stock.rate_limited",
            Self::BadRequest
            | Self::Unauthorized
            | Self::ProviderNotFound
            | Self::ProviderError
            | Self::Unavailable => "bot.stock.unavailable",
        }
    }
}

impl GenerateError {
    pub fn failure(&self) -> Failure<'_> {
        let Self::Snapshot(snapshot) = self else {
            return Failure::Unavailable;
        };
        match snapshot {
            SnapshotError::Resolve(ResolveError::NotFound) | SnapshotError::StockMissing => {
                Failure::NotFound
            }
            SnapshotError::Candles(CandleError::Insufficient) => Failure::InsufficientData,
            SnapshotError::Resolve(ResolveError::Ambiguous(ambiguous)) => {
                Failure::Ambiguous(ambiguous)
            }
            SnapshotError::Resolve(ResolveError::Catalog(catalog)) => match &catalog.failure {
                CatalogFailure::Provider(error) => error.failure,
                CatalogFailure::TooLarge | CatalogFailure::Build(_) => Failure::Unavailable,
            },
            other => other
                .provider_error()
                .map_or(Failure::Unavailable, |error| error.failure),
        }
    }
}
