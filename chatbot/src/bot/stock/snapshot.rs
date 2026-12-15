use std::collections::BTreeMap;
use std::sync::Arc;

use time::OffsetDateTime;

use super::data::{DailyHistory, Instrument, TradingDay};
use super::decimal;
use super::error::DataError;
use super::error::{CandleError, SnapshotError};
use super::indicators::{CandlePoint, period_returns, price_range};
use super::market_state::{MarketState, state_at};
use super::resolver::SymbolResolver;
use super::snapshot_model::{PriceChange, Snapshot, SnapshotParts};
use crate::market::{Candle, CandlePage, Code, Currency, Market, Price};

pub(super) const TARGET_CANDLES: usize = 253;
pub(super) const MAX_CANDLE_PAGES: usize = 4;
pub(super) const CANDLE_PAGE_SIZE: u16 = 200;

pub trait MarketData: Send + Sync {
    fn instrument(
        &self,
        symbol: &str,
    ) -> impl Future<Output = Result<Option<Instrument>, DataError>> + Send;

    fn price(&self, symbol: &str) -> impl Future<Output = Result<Option<Price>, DataError>> + Send;

    fn adjusted_daily(
        &self,
        request: DailyHistory,
    ) -> impl Future<Output = Result<CandlePage, DataError>> + Send;

    fn trading_day(
        &self,
        market: Market,
    ) -> impl Future<Output = Result<TradingDay, DataError>> + Send;
}

impl<T: MarketData> MarketData for Arc<T> {
    fn instrument(
        &self,
        symbol: &str,
    ) -> impl Future<Output = Result<Option<Instrument>, DataError>> + Send {
        T::instrument(self, symbol)
    }

    fn price(&self, symbol: &str) -> impl Future<Output = Result<Option<Price>, DataError>> + Send {
        T::price(self, symbol)
    }

    fn adjusted_daily(
        &self,
        request: DailyHistory,
    ) -> impl Future<Output = Result<CandlePage, DataError>> + Send {
        T::adjusted_daily(self, request)
    }

    fn trading_day(
        &self,
        market: Market,
    ) -> impl Future<Output = Result<TradingDay, DataError>> + Send {
        T::trading_day(self, market)
    }
}

pub struct SnapshotBuilder<R, D> {
    resolver: R,
    data: D,
    clock: fn() -> OffsetDateTime,
}

struct Quote {
    stock: Instrument,
    currency: Currency,
    price_text: String,
    timestamp: OffsetDateTime,
    price: decimal::Parsed,
    shares: decimal::Parsed,
}

impl<R: SymbolResolver, D: MarketData> SnapshotBuilder<R, D> {
    pub fn new(resolver: R, data: D) -> Self {
        Self {
            resolver,
            data,
            clock: OffsetDateTime::now_utc,
        }
    }

    #[must_use]
    pub fn with_clock(self, clock: fn() -> OffsetDateTime) -> Self {
        Self { clock, ..self }
    }

    pub async fn build(&self, query: &str) -> Result<Snapshot, SnapshotError> {
        let resolution = self
            .resolver
            .resolve(query)
            .await
            .map_err(SnapshotError::Resolve)?;
        let quote = self.quote(&resolution.symbol).await?;
        let candles = self
            .candles(&resolution.symbol, quote.currency)
            .await
            .map_err(SnapshotError::Candles)?;
        let market = self
            .market_state(&quote.stock.market, (self.clock)())
            .await?;
        assemble(quote, candles, market)
    }

    async fn quote(&self, symbol: &str) -> Result<Quote, SnapshotError> {
        let stock = self
            .data
            .instrument(symbol)
            .await
            .map_err(SnapshotError::Stock)?
            .ok_or(SnapshotError::StockMissing)?;
        let price = self
            .data
            .price(symbol)
            .await
            .map_err(SnapshotError::Price)?
            .ok_or(SnapshotError::PriceMissing)?;
        quote(stock, &price)
    }

    async fn candles(
        &self,
        symbol: &str,
        currency: Currency,
    ) -> Result<Vec<CandlePoint>, CandleError> {
        let mut history = History::default();
        let mut before = None;
        for _ in 0..MAX_CANDLE_PAGES {
            let request = DailyHistory {
                symbol: symbol.to_owned(),
                count: CANDLE_PAGE_SIZE,
                before,
            };
            let page = self
                .data
                .adjusted_daily(request)
                .await
                .map_err(CandleError::Provider)?;
            history.extend(&page.candles, currency)?;
            if history.len() >= TARGET_CANDLES {
                return history.finish(true);
            }
            let Some(next) = page.next_before else {
                return history.finish(true);
            };
            if before.is_some_and(|previous| next >= previous) {
                return Err(CandleError::NotAdvancing);
            }
            before = Some(next);
        }
        history.finish(false)
    }

    async fn market_state(
        &self,
        market: &Code<Market>,
        at: OffsetDateTime,
    ) -> Result<(Market, MarketState), SnapshotError> {
        let market = market
            .known()
            .ok_or_else(|| SnapshotError::UnsupportedMarket(market.to_string()))?;
        let today = self
            .data
            .trading_day(market)
            .await
            .map_err(SnapshotError::Calendar)?;
        let sessions = [
            (MarketState::Day, today.day),
            (MarketState::Pre, today.pre),
            (MarketState::Regular, today.regular),
            (MarketState::After, today.after),
        ];
        let state = state_at(at, &sessions).map_err(SnapshotError::Session)?;
        Ok((market, state))
    }
}

fn quote(stock: Instrument, price: &Price) -> Result<Quote, SnapshotError> {
    if stock.currency != price.currency {
        return Err(SnapshotError::CurrencyMismatch);
    }
    let currency = stock
        .currency
        .known()
        .ok_or_else(|| SnapshotError::UnsupportedCurrency(stock.currency.to_string()))?;
    let timestamp = price
        .timestamp
        .ok_or(SnapshotError::PriceTimestampMissing)?;
    let parsed_price = decimal::parse(&price.last_price, true)
        .map_err(|error| SnapshotError::Decimal("current price", error))?;
    let shares = decimal::parse(&stock.shares_outstanding, false)
        .map_err(|error| SnapshotError::Decimal("shares outstanding", error))?;
    if shares.value < 0.0 {
        return Err(SnapshotError::NegativeShares);
    }
    Ok(Quote {
        price_text: price.last_price.trim().to_owned(),
        stock,
        currency,
        timestamp,
        price: parsed_price,
        shares,
    })
}

fn assemble(
    quote: Quote,
    candles: Vec<CandlePoint>,
    (market, market_state): (Market, MarketState),
) -> Result<Snapshot, SnapshotError> {
    let (period_high, period_low) =
        price_range(&candles).ok_or(SnapshotError::Candles(CandleError::Insufficient))?;
    let price = quote.price.value;
    let change = candles.len().checked_sub(2).map(|index| {
        let previous_close = candles[index].close;
        let change = price - previous_close;
        PriceChange {
            previous_close,
            change,
            percent: change / previous_close * 100.0,
        }
    });
    let market_cap = quote.shares.exact.truncated_product(&quote.price.exact);
    let parts = SnapshotParts {
        symbol: quote.stock.symbol,
        name: quote.stock.name,
        english_name: quote.stock.english_name,
        market,
        currency: quote.currency,
        price_text: quote.price_text,
        price,
        price_timestamp: quote.timestamp,
        change,
        period_high,
        period_low,
        returns: period_returns(price, &candles),
        market_cap,
        market_state,
        candles,
    };
    Snapshot::new(parts).map_err(SnapshotError::Invalid)
}

#[derive(Default)]
struct History(BTreeMap<i128, CandlePoint>);

impl History {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn extend(&mut self, candles: &[Candle], currency: Currency) -> Result<(), CandleError> {
        for raw in candles {
            let point = candle_point(raw, currency)?;
            let key = point.time.unix_timestamp_nanos();
            if self.0.get(&key).is_some_and(|existing| *existing != point) {
                return Err(CandleError::Conflict(point.time));
            }
            self.0.insert(key, point);
        }
        Ok(())
    }

    fn finish(self, complete: bool) -> Result<Vec<CandlePoint>, CandleError> {
        if self.0.len() < TARGET_CANDLES && !complete {
            return Err(CandleError::PageLimit);
        }
        if self.0.is_empty() {
            return Err(CandleError::Insufficient);
        }
        let skip = self.0.len().saturating_sub(TARGET_CANDLES);
        Ok(self.0.into_values().skip(skip).collect())
    }
}

fn candle_point(raw: &Candle, currency: Currency) -> Result<CandlePoint, CandleError> {
    if raw.currency != Code::Known(currency) {
        return Err(CandleError::CurrencyMismatch);
    }
    let field = |name: &'static str, text: &str, positive: bool| {
        decimal::parse(text, positive)
            .map(|parsed| parsed.value)
            .map_err(|error| CandleError::Decimal(name, error))
    };
    let point = CandlePoint {
        time: raw.timestamp,
        open: field("open", &raw.open_price, true)?,
        high: field("high", &raw.high_price, true)?,
        low: field("low", &raw.low_price, true)?,
        close: field("close", &raw.close_price, true)?,
        volume: field("volume", &raw.volume, false)?,
    };
    if point.volume < 0.0 {
        return Err(CandleError::NegativeVolume);
    }
    if point.low > point.open
        || point.low > point.close
        || point.high < point.open
        || point.high < point.close
        || point.low > point.high
    {
        return Err(CandleError::InvalidRange);
    }
    Ok(point)
}
