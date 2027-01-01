use time::OffsetDateTime;

use crate::market::{Code, Currency, Market, SecurityType};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Resolution {
    pub symbol: String,
    pub name: String,
    pub market: Market,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub symbol: String,
    pub name: String,
    pub security_type: Code<SecurityType>,
    pub is_common_share: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instrument {
    pub symbol: String,
    pub name: String,
    pub market: Code<Market>,
    pub currency: Code<Currency>,
    pub shares_outstanding: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DailyHistory {
    pub symbol: String,
    pub count: u16,
    pub before: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TradingSession {
    pub start: Option<OffsetDateTime>,
    pub end: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TradingDay {
    pub day: Option<TradingSession>,
    pub pre: Option<TradingSession>,
    pub regular: Option<TradingSession>,
    pub after: Option<TradingSession>,
}
