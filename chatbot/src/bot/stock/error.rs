use thiserror::Error;
use time::OffsetDateTime;

use super::decimal::DecimalError;
use super::market_state::SessionError;
use super::render::RenderError;
use super::resolver::{AmbiguousError, CatalogFailure, ResolveError};
use super::snapshot_model::InvalidSnapshot;
use crate::integrations::tossinvest::{self, ErrorKind};

#[derive(Debug, Error)]
pub enum CandleError {
    #[error("fetch daily candles")]
    Provider(#[source] tossinvest::Error),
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
    Stock(#[source] tossinvest::Error),
    #[error("load stock details: stock is not found")]
    StockMissing,
    #[error("load current stock price")]
    Price(#[source] tossinvest::Error),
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
    Calendar(#[source] tossinvest::Error),
    #[error("load stock market state")]
    Session(#[source] SessionError),
    #[error("validate stock snapshot")]
    Invalid(#[source] InvalidSnapshot),
}

impl SnapshotError {
    pub const fn provider_error(&self) -> Option<&tossinvest::Error> {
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
    Provider(ErrorKind),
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
            Self::Provider(ErrorKind::BadRequest) => "provider_bad_request",
            Self::Provider(ErrorKind::Unauthorized) => "provider_unauthorized",
            Self::Provider(ErrorKind::NotFound) => "provider_not_found",
            Self::Provider(_) => "provider_provider_error",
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
            Self::Provider(_) | Self::Unavailable => "bot.stock.unavailable",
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
                CatalogFailure::Provider(error) => provider_failure(error),
                CatalogFailure::TooLarge | CatalogFailure::Build(_) => Failure::Unavailable,
            },
            other => other
                .provider_error()
                .map_or(Failure::Unavailable, provider_failure),
        }
    }
}

fn provider_failure(error: &tossinvest::Error) -> Failure<'static> {
    if error.throttled().is_some() {
        return Failure::RateLimited;
    }
    match error.api_error().map(|api| api.kind) {
        Some(ErrorKind::Forbidden) => Failure::AccessBlocked,
        Some(ErrorKind::RateLimited) => Failure::RateLimited,
        Some(kind) => Failure::Provider(kind),
        None => Failure::Unavailable,
    }
}
