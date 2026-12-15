use thiserror::Error;
use time::OffsetDateTime;

use super::decimal::DecimalError;
use super::market_state::SessionError;
use super::render::RenderError;
use super::resolver::{AmbiguousError, CatalogFailure, ResolveError};
use super::snapshot_model::InvalidSnapshot;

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
    RenderTask(#[source] tokio::task::JoinError),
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
