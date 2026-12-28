use http::Method;

pub const TOKEN_PATH: &str = "/oauth2/token";

#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum ReadOperation {
    Stocks,
    StocksAll,
    Prices,
    Candles,
    MarketCalendarKr,
    MarketCalendarUs,
}

impl ReadOperation {
    pub const ALL: [Self; 6] = [
        Self::Stocks,
        Self::StocksAll,
        Self::Prices,
        Self::Candles,
        Self::MarketCalendarKr,
        Self::MarketCalendarUs,
    ];

    pub const fn path(self) -> &'static str {
        match self {
            Self::Stocks => "/api/v1/stocks",
            Self::StocksAll => "/api/v1/stocks/all",
            Self::Prices => "/api/v1/prices",
            Self::Candles => "/api/v1/candles",
            Self::MarketCalendarKr => "/api/v1/market-calendar/KR",
            Self::MarketCalendarUs => "/api/v1/market-calendar/US",
        }
    }

    pub(super) const fn group(self) -> ApiGroup {
        match self {
            Self::Stocks => ApiGroup::Stock,
            Self::StocksAll => ApiGroup::StockAll,
            Self::Prices => ApiGroup::MarketData,
            Self::Candles => ApiGroup::MarketDataChart,
            Self::MarketCalendarKr | Self::MarketCalendarUs => ApiGroup::MarketInfo,
        }
    }
}

pub fn pinned_routes() -> impl Iterator<Item = (Method, &'static str)> {
    std::iter::once((Method::POST, TOKEN_PATH)).chain(
        ReadOperation::ALL
            .into_iter()
            .map(|operation| (Method::GET, operation.path())),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApiGroup {
    OAuth,
    Stock,
    StockAll,
    MarketInfo,
    MarketData,
    MarketDataChart,
}

impl ApiGroup {
    pub(super) const ALL: [Self; 6] = [
        Self::OAuth,
        Self::Stock,
        Self::StockAll,
        Self::MarketInfo,
        Self::MarketData,
        Self::MarketDataChart,
    ];

    pub(super) const fn requests_per_second(self) -> u32 {
        match self {
            Self::OAuth | Self::Stock => 5,
            Self::StockAll => 1,
            Self::MarketInfo => 3,
            Self::MarketData => 15,
            Self::MarketDataChart => 20,
        }
    }

    pub(super) const fn index(self) -> usize {
        match self {
            Self::OAuth => 0,
            Self::Stock => 1,
            Self::StockAll => 2,
            Self::MarketInfo => 3,
            Self::MarketData => 4,
            Self::MarketDataChart => 5,
        }
    }
}
