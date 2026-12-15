#[cfg(test)]
mod tests;

use crate::bot::stock::{
    CatalogSource, DailyHistory, DataError, Failure, Instrument, Listing, MarketData, TradingDay,
    TradingSession,
};
use crate::integrations::tossinvest::{self, Client, ErrorKind, ListFilter, StockStatus};
use crate::market::{CandlePage, Market, Price};
use crate::platform::plaintext::fold_eq_ascii;

impl From<tossinvest::Error> for DataError {
    fn from(error: tossinvest::Error) -> Self {
        let failure = if error.throttled().is_some() {
            Failure::RateLimited
        } else {
            match error.api_error().map(|api| api.kind) {
                Some(ErrorKind::Forbidden) => Failure::AccessBlocked,
                Some(ErrorKind::RateLimited) => Failure::RateLimited,
                Some(ErrorKind::BadRequest) => Failure::BadRequest,
                Some(ErrorKind::Unauthorized) => Failure::Unauthorized,
                Some(ErrorKind::NotFound) => Failure::ProviderNotFound,
                Some(ErrorKind::Provider) => Failure::ProviderError,
                None => Failure::Unavailable,
            }
        };
        Self {
            failure,
            source: Box::new(error),
        }
    }
}

impl CatalogSource for Client {
    async fn list_stocks(&self, market: Market) -> Result<Vec<Listing>, DataError> {
        let filter = ListFilter {
            status: Some(StockStatus::Active),
            ..ListFilter::default()
        };
        let rows = self.list_stocks(market, filter).await?;
        Ok(rows
            .into_iter()
            .map(|row| Listing {
                symbol: row.symbol,
                name: row.name,
                security_type: row.security_type,
                is_common_share: row.is_common_share,
            })
            .collect())
    }
}

impl MarketData for Client {
    async fn instrument(&self, symbol: &str) -> Result<Option<Instrument>, DataError> {
        Ok(self
            .stocks(&[symbol])
            .await?
            .into_iter()
            .find(|row| fold_eq_ascii(&row.symbol, symbol))
            .map(|row| Instrument {
                symbol: row.symbol,
                name: row.name,
                english_name: row.english_name,
                market: row.market,
                currency: row.currency,
                shares_outstanding: row.shares_outstanding,
            }))
    }

    async fn price(&self, symbol: &str) -> Result<Option<Price>, DataError> {
        Ok(self
            .prices(&[symbol])
            .await?
            .into_iter()
            .find(|row| fold_eq_ascii(&row.symbol, symbol)))
    }

    async fn adjusted_daily(&self, request: DailyHistory) -> Result<CandlePage, DataError> {
        self.candles(&request.into()).await.map_err(DataError::from)
    }

    async fn trading_day(&self, market: Market) -> Result<TradingDay, DataError> {
        if market.is_us() {
            let today = self.us_market_calendar(None).await?.today;
            return Ok(today.into());
        }
        let today = self.kr_market_calendar(None).await?.today;
        Ok(today.integrated.map_or_default(TradingDay::from))
    }
}

impl From<DailyHistory> for tossinvest::CandleRequest {
    fn from(request: DailyHistory) -> Self {
        Self {
            symbol: request.symbol,
            count: request.count,
            before: request.before,
            interval: tossinvest::CandleInterval::Day,
            adjusted: true,
        }
    }
}

impl From<tossinvest::Session> for TradingSession {
    fn from(input: tossinvest::Session) -> Self {
        Self {
            start: input.start,
            end: input.end,
        }
    }
}

impl From<tossinvest::IntegratedHours> for TradingDay {
    fn from(hours: tossinvest::IntegratedHours) -> Self {
        Self {
            day: None,
            pre: hours.pre.map(TradingSession::from),
            regular: hours.regular.map(TradingSession::from),
            after: hours.after.map(TradingSession::from),
        }
    }
}

impl From<tossinvest::UsMarketDay> for TradingDay {
    fn from(today: tossinvest::UsMarketDay) -> Self {
        Self {
            day: today.day_market.map(TradingSession::from),
            pre: today.pre_market.map(TradingSession::from),
            regular: today.regular_market.map(TradingSession::from),
            after: today.after_market.map(TradingSession::from),
        }
    }
}
