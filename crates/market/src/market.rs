use std::cmp::Ordering;
use std::fmt;

use time::OffsetDateTime;

pub(crate) trait MarketCode: Sized {
    fn from_code(code: &str) -> Option<Self>;
}

macro_rules! market_code {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn parse(code: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|known| known.as_str() == code)
            }
        }

        impl MarketCode for $name {
            fn from_code(code: &str) -> Option<Self> {
                Self::parse(code)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

market_code!(Market {
    Kospi => "KOSPI",
    Kosdaq => "KOSDAQ",
    Nyse => "NYSE",
    Nasdaq => "NASDAQ",
    Amex => "AMEX",
    KrEtc => "KR_ETC",
    UsEtc => "US_ETC",
});

market_code!(StockStatus {
    Scheduled => "SCHEDULED",
    Active => "ACTIVE",
    Delisted => "DELISTED",
});

market_code!(SecurityType {
    Stock => "STOCK",
    ForeignStock => "FOREIGN_STOCK",
    DepositaryReceipt => "DEPOSITARY_RECEIPT",
    InfrastructureFund => "INFRASTRUCTURE_FUND",
    Reit => "REIT",
    Etf => "ETF",
    ForeignEtf => "FOREIGN_ETF",
    Etn => "ETN",
    StockWarrants => "STOCK_WARRANTS",
});

market_code!(Currency {
    Krw => "KRW",
    Usd => "USD",
});

impl Market {
    pub const fn is_us(self) -> bool {
        matches!(self, Self::Nyse | Self::Nasdaq | Self::Amex | Self::UsEtc)
    }
}

impl PartialOrd for Market {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Market {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Code<T> {
    Known(T),
    Unrecognized(String),
}

impl<T: Copy> Code<T> {
    pub const fn known(&self) -> Option<T> {
        match self {
            Self::Known(value) => Some(*value),
            Self::Unrecognized(_) => None,
        }
    }
}

impl<T: Copy + fmt::Display> fmt::Display for Code<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Known(value) => value.fmt(formatter),
            Self::Unrecognized(raw) => formatter.write_str(raw),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Price {
    pub symbol: String,
    pub timestamp: Option<OffsetDateTime>,
    pub last_price: String,
    pub currency: Code<Currency>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candle {
    pub timestamp: OffsetDateTime,
    pub open_price: String,
    pub high_price: String,
    pub low_price: String,
    pub close_price: String,
    pub volume: String,
    pub currency: Code<Currency>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CandlePage {
    pub candles: Vec<Candle>,
    pub next_before: Option<OffsetDateTime>,
}
