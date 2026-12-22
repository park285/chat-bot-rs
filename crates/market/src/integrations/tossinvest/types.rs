use time::OffsetDateTime;

pub use crate::market::{Candle, CandlePage, Code, Currency, Market, Price, SecurityType};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StockInfo {
    pub symbol: String,
    pub name: String,
    pub market: Code<Market>,
    pub currency: Code<Currency>,
    pub shares_outstanding: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedStock {
    pub symbol: String,
    pub name: String,
    pub security_type: Code<SecurityType>,
    pub is_common_share: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub start: Option<OffsetDateTime>,
    pub end: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntegratedHours {
    pub pre: Option<Session>,
    pub regular: Option<Session>,
    pub after: Option<Session>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KrMarketDay {
    pub integrated: Option<IntegratedHours>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsMarketDay {
    pub day_market: Option<Session>,
    pub pre_market: Option<Session>,
    pub regular_market: Option<Session>,
    pub after_market: Option<Session>,
}
