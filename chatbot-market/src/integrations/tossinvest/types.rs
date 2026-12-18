use time::OffsetDateTime;

pub use crate::market::{
    Candle, CandlePage, Code, Currency, Market, Price, SecurityType, StockStatus,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KoreanMarketDetail {
    pub liquidation_trading: bool,
    pub nxt_supported: bool,
    pub krx_trading_suspended: bool,
    pub nxt_trading_suspended: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StockInfo {
    pub symbol: String,
    pub name: String,
    pub english_name: String,
    pub isin_code: String,
    pub market: Code<Market>,
    pub security_type: Code<SecurityType>,
    pub is_common_share: bool,
    pub status: Code<StockStatus>,
    pub currency: Code<Currency>,
    pub list_date: Option<String>,
    pub delist_date: Option<String>,
    pub shares_outstanding: String,
    pub leverage_factor: Option<String>,
    pub korean_market_detail: Option<KoreanMarketDetail>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedStock {
    pub symbol: String,
    pub name: String,
    pub security_type: Code<SecurityType>,
    pub is_common_share: bool,
    pub isin_code: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub start: Option<OffsetDateTime>,
    pub auction_start: Option<OffsetDateTime>,
    pub auction_end: Option<OffsetDateTime>,
    pub end: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntegratedHours {
    pub pre: Option<Session>,
    pub regular: Option<Session>,
    pub after: Option<Session>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KrMarketDay {
    pub date: String,
    pub integrated: Option<IntegratedHours>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KrMarketCalendar {
    pub today: KrMarketDay,
    pub previous_business_day: KrMarketDay,
    pub next_business_day: KrMarketDay,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsMarketDay {
    pub date: String,
    pub day_market: Option<Session>,
    pub pre_market: Option<Session>,
    pub regular_market: Option<Session>,
    pub after_market: Option<Session>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsMarketCalendar {
    pub today: UsMarketDay,
    pub previous_business_day: UsMarketDay,
    pub next_business_day: UsMarketDay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListFilter {
    pub status: Option<StockStatus>,
    pub security_type: Option<SecurityType>,
    pub common_share: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandleInterval {
    Minute,
    Day,
}

impl CandleInterval {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "1m",
            Self::Day => "1d",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandleRequest {
    pub symbol: String,
    pub interval: CandleInterval,
    pub count: u16,
    pub before: Option<OffsetDateTime>,
    pub adjusted: bool,
}
