mod client;
mod error;
mod limiter;
mod operation;
mod query;
mod types;
mod wire;

#[cfg(test)]
mod tests;

pub use client::{Client, ClientOptions, DEFAULT_BASE_URL};
pub use error::{
    ApiError, ClientError, DecodeError, Error, ErrorKind, InvalidRequest, TokenError,
    TransportError,
};
pub use limiter::Throttled;
pub use operation::{ReadOperation, TOKEN_PATH, pinned_routes};
pub use types::{
    Candle, CandleInterval, CandlePage, CandleRequest, Code, Currency, IntegratedHours,
    KoreanMarketDetail, KrMarketCalendar, KrMarketDay, ListFilter, ListedStock, Market, Price,
    SecurityType, Session, StockInfo, StockStatus, UsMarketCalendar, UsMarketDay,
};

const MAX_RESPONSE_BYTES: u64 = 16 << 20;
const MAX_CANDLE_COUNT: u16 = 200;
const MAX_SYMBOLS_PER_REQUEST: usize = 200;
