use thiserror::Error;
use time::OffsetDateTime;

use super::indicators::{CandlePoint, PeriodReturns};
use super::market_state::MarketState;
use super::snapshot::TARGET_CANDLES;
use crate::integrations::tossinvest::{Currency, Market};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceChange {
    pub previous_close: f64,
    pub change: f64,
    pub percent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotParts {
    pub symbol: String,
    pub name: String,
    pub english_name: String,
    pub market: Market,
    pub currency: Currency,
    pub price_text: String,
    pub price: f64,
    pub price_timestamp: OffsetDateTime,
    pub change: Option<PriceChange>,
    pub period_high: f64,
    pub period_low: f64,
    pub returns: PeriodReturns,
    pub market_cap: String,
    pub market_state: MarketState,
    pub candles: Vec<CandlePoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum InvalidSnapshot {
    #[error("stock identity is missing")]
    Identity,
    #[error("stock price or currency is invalid")]
    Price,
    #[error("stock price change is invalid")]
    Change,
    #[error("stock summary values are invalid")]
    Summary,
    #[error("stock market capitalization is not a non-negative integer")]
    MarketCap,
    #[error("stock period return is invalid")]
    Return,
    #[error("stock chart history is insufficient")]
    EmptyHistory,
    #[error("stock chart history exceeds 253 candles")]
    LongHistory,
    #[error("stock candles are invalid: candle contains non-finite value")]
    NonFiniteCandle,
    #[error("stock candle values are invalid")]
    CandleValues,
    #[error("stock candles are not strictly ordered")]
    CandleOrder,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot(SnapshotParts);

impl Snapshot {
    pub fn new(parts: SnapshotParts) -> Result<Self, InvalidSnapshot> {
        validate_identity(&parts)?;
        validate_summary(&parts)?;
        validate_candles(&parts.candles)?;
        Ok(Self(parts))
    }

    pub const fn parts(&self) -> &SnapshotParts {
        &self.0
    }

    pub fn into_parts(self) -> SnapshotParts {
        self.0
    }
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn validate_identity(parts: &SnapshotParts) -> Result<(), InvalidSnapshot> {
    if parts.name.trim().is_empty() || parts.symbol.trim().is_empty() {
        return Err(InvalidSnapshot::Identity);
    }
    if parts.price_text.trim().is_empty() || !positive(parts.price) {
        return Err(InvalidSnapshot::Price);
    }
    Ok(())
}

fn validate_summary(parts: &SnapshotParts) -> Result<(), InvalidSnapshot> {
    let change_valid = match parts.change {
        None => parts.candles.len() == 1,
        Some(change) => {
            positive(change.previous_close)
                && change.change.is_finite()
                && change.percent.is_finite()
        }
    };
    if !change_valid {
        return Err(InvalidSnapshot::Change);
    }
    if !positive(parts.period_high)
        || !positive(parts.period_low)
        || parts.period_high < parts.period_low
    {
        return Err(InvalidSnapshot::Summary);
    }
    if parts.market_cap.is_empty() || !parts.market_cap.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InvalidSnapshot::MarketCap);
    }
    if parts
        .returns
        .values()
        .iter()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(InvalidSnapshot::Return);
    }
    Ok(())
}

fn validate_candles(candles: &[CandlePoint]) -> Result<(), InvalidSnapshot> {
    if candles.is_empty() {
        return Err(InvalidSnapshot::EmptyHistory);
    }
    if candles.len() > TARGET_CANDLES {
        return Err(InvalidSnapshot::LongHistory);
    }
    if candles
        .iter()
        .any(|candle| candle.values().iter().any(|value| !value.is_finite()))
    {
        return Err(InvalidSnapshot::NonFiniteCandle);
    }
    if !candles.iter().all(valid_candle) {
        return Err(InvalidSnapshot::CandleValues);
    }
    if candles.windows(2).any(|pair| pair[0].time >= pair[1].time) {
        return Err(InvalidSnapshot::CandleOrder);
    }
    Ok(())
}

fn valid_candle(candle: &CandlePoint) -> bool {
    [candle.open, candle.high, candle.low, candle.close]
        .into_iter()
        .all(|value| value > 0.0)
        && candle.volume >= 0.0
        && candle.low <= candle.open.min(candle.close)
        && candle.high >= candle.open.max(candle.close)
        && candle.low <= candle.high
}
