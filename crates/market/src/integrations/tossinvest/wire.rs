use chatbot_platform::jsonstrict::{self, JsonObject};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, Time};

use super::types::{
    Candle, CandlePage, Code, Currency, IntegratedHours, KoreanMarketDetail, KrMarketCalendar,
    KrMarketDay, ListedStock, Market, Price, SecurityType, Session, StockInfo, StockStatus,
    UsMarketCalendar, UsMarketDay,
};
use crate::market::MarketCode;

pub(super) const REQUIRED_FIELD_EMPTY: &str = "required field is empty";

pub(super) trait Validate {
    type Output;

    fn validate(self) -> Result<Self::Output, &'static str>;
}

pub(super) fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<Option<T>, serde_json::Error> {
    jsonstrict::from_slice::<Option<JsonObject<T>>>(body)
        .map(|value| value.map(|JsonObject(value)| value))
}

#[derive(Deserialize)]
#[serde(bound = "T: Deserialize<'de>")]
pub(super) struct Envelope<T> {
    pub(super) result: Option<T>,
}

pub(super) type Objects<T> = Vec<JsonObject<T>>;

#[derive(Deserialize)]
pub(super) struct TokenResponse {
    pub(super) access_token: Option<String>,
    pub(super) token_type: Option<String>,
    pub(super) expires_in: Option<i64>,
}

#[derive(Default, Deserialize)]
pub(super) struct OAuthErrorResponse {
    pub(super) error: Option<String>,
    #[serde(rename = "error_description")]
    _description: Option<String>,
}

#[derive(Default, Deserialize)]
pub(super) struct ApiErrorResponse {
    pub(super) error: Option<JsonObject<ApiErrorBody>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApiErrorBody {
    pub(super) request_id: Option<String>,
    pub(super) code: Option<String>,
    #[serde(rename = "message")]
    _message: Option<String>,
    #[serde(rename = "data")]
    _data: Option<serde_json::Map<String, serde_json::Value>>,
}

type TimeField<E> = Result<Option<OffsetDateTime>, E>;

fn rfc3339<'de, D: Deserializer<'de>>(deserializer: D) -> TimeField<D::Error> {
    let Some(text) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    if text.as_bytes().get(10) != Some(&b'T') || text.ends_with('z') {
        return Err(D::Error::custom(
            "timestamp separators must be uppercase T and Z",
        ));
    }
    let parsed = OffsetDateTime::parse(&text, &Rfc3339).map_err(D::Error::custom)?;
    Ok((!is_year_one(parsed)).then_some(parsed))
}

fn is_year_one(value: OffsetDateTime) -> bool {
    Date::from_calendar_date(1, Month::January, 1)
        .is_ok_and(|date| value == date.with_time(Time::MIDNIGHT).assume_utc())
}

fn filled(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

fn code<T: MarketCode>(value: Option<String>) -> Option<Code<T>> {
    filled(value).map(|raw| T::from_code(&raw).map_or(Code::Unrecognized(raw), Code::Known))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireKoreanDetail {
    liquidation_trading: Option<bool>,
    nxt_supported: Option<bool>,
    krx_trading_suspended: Option<bool>,
    nxt_trading_suspended: Option<bool>,
}

impl WireKoreanDetail {
    fn into_detail(self) -> Option<KoreanMarketDetail> {
        Some(KoreanMarketDetail {
            liquidation_trading: self.liquidation_trading?,
            nxt_supported: self.nxt_supported?,
            krx_trading_suspended: self.krx_trading_suspended?,
            nxt_trading_suspended: self.nxt_trading_suspended,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireStockInfo {
    symbol: Option<String>,
    name: Option<String>,
    english_name: Option<String>,
    isin_code: Option<String>,
    market: Option<String>,
    security_type: Option<String>,
    is_common_share: Option<bool>,
    status: Option<String>,
    currency: Option<String>,
    list_date: Option<String>,
    delist_date: Option<String>,
    shares_outstanding: Option<String>,
    leverage_factor: Option<String>,
    korean_market_detail: Option<JsonObject<WireKoreanDetail>>,
}

impl Validate for WireStockInfo {
    type Output = StockInfo;

    fn validate(mut self) -> Result<StockInfo, &'static str> {
        let korean_market_detail = match self.korean_market_detail.take() {
            Some(JsonObject(detail)) => Some(
                detail
                    .into_detail()
                    .ok_or("required Korean market detail field is empty")?,
            ),
            None => None,
        };
        self.into_stock(korean_market_detail)
            .ok_or(REQUIRED_FIELD_EMPTY)
    }
}

impl WireStockInfo {
    fn into_stock(self, korean_market_detail: Option<KoreanMarketDetail>) -> Option<StockInfo> {
        Some(StockInfo {
            symbol: filled(self.symbol)?,
            name: filled(self.name)?,
            english_name: filled(self.english_name)?,
            isin_code: filled(self.isin_code)?,
            market: code::<Market>(self.market)?,
            security_type: code::<SecurityType>(self.security_type)?,
            is_common_share: self.is_common_share?,
            status: code::<StockStatus>(self.status)?,
            currency: code::<Currency>(self.currency)?,
            list_date: self.list_date,
            delist_date: self.delist_date,
            shares_outstanding: filled(self.shares_outstanding)?,
            leverage_factor: self.leverage_factor,
            korean_market_detail,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireListedStock {
    symbol: Option<String>,
    name: Option<String>,
    security_type: Option<String>,
    is_common_share: Option<bool>,
    isin_code: Option<String>,
}

impl Validate for WireListedStock {
    type Output = ListedStock;

    fn validate(self) -> Result<ListedStock, &'static str> {
        (|| {
            Some(ListedStock {
                symbol: filled(self.symbol)?,
                name: filled(self.name)?,
                security_type: code::<SecurityType>(self.security_type)?,
                is_common_share: self.is_common_share?,
                isin_code: filled(self.isin_code)?,
            })
        })()
        .ok_or(REQUIRED_FIELD_EMPTY)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WirePrice {
    symbol: Option<String>,
    #[serde(default, deserialize_with = "rfc3339")]
    timestamp: Option<OffsetDateTime>,
    last_price: Option<String>,
    currency: Option<String>,
}

impl Validate for WirePrice {
    type Output = Price;

    fn validate(self) -> Result<Price, &'static str> {
        (|| {
            Some(Price {
                symbol: filled(self.symbol)?,
                timestamp: self.timestamp,
                last_price: filled(self.last_price)?,
                currency: code::<Currency>(self.currency)?,
            })
        })()
        .ok_or(REQUIRED_FIELD_EMPTY)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireCandle {
    #[serde(default, deserialize_with = "rfc3339")]
    timestamp: Option<OffsetDateTime>,
    open_price: Option<String>,
    high_price: Option<String>,
    low_price: Option<String>,
    close_price: Option<String>,
    volume: Option<String>,
    currency: Option<String>,
}

impl Validate for WireCandle {
    type Output = Candle;

    fn validate(self) -> Result<Candle, &'static str> {
        (|| {
            Some(Candle {
                timestamp: self.timestamp?,
                open_price: filled(self.open_price)?,
                high_price: filled(self.high_price)?,
                low_price: filled(self.low_price)?,
                close_price: filled(self.close_price)?,
                volume: filled(self.volume)?,
                currency: code::<Currency>(self.currency)?,
            })
        })()
        .ok_or(REQUIRED_FIELD_EMPTY)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireCandlePage {
    pub(super) candles: Option<Objects<WireCandle>>,
    #[serde(default, deserialize_with = "rfc3339")]
    pub(super) next_before: Option<OffsetDateTime>,
}

impl WireCandlePage {
    pub(super) fn validate(self, limit: usize) -> Result<CandlePage, &'static str> {
        let candles = self.candles.ok_or("candles is missing")?;
        if candles.len() > limit {
            return Err("candle page exceeds the requested count");
        }
        let candles = candles
            .into_iter()
            .map(|JsonObject(candle)| candle.validate())
            .collect::<Result<_, _>>()?;
        Ok(CandlePage {
            candles,
            next_before: self.next_before,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireSession {
    #[serde(default, rename = "startTime", deserialize_with = "rfc3339")]
    start: Option<OffsetDateTime>,
    #[serde(
        default,
        rename = "singlePriceAuctionStartTime",
        deserialize_with = "rfc3339"
    )]
    auction_start: Option<OffsetDateTime>,
    #[serde(
        default,
        rename = "singlePriceAuctionEndTime",
        deserialize_with = "rfc3339"
    )]
    auction_end: Option<OffsetDateTime>,
    #[serde(default, rename = "endTime", deserialize_with = "rfc3339")]
    end: Option<OffsetDateTime>,
}

type WireSlot = Option<JsonObject<WireSession>>;

impl From<JsonObject<WireSession>> for Session {
    fn from(JsonObject(session): JsonObject<WireSession>) -> Self {
        Self {
            start: session.start,
            auction_start: session.auction_start,
            auction_end: session.auction_end,
            end: session.end,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct WireIntegrated {
    #[serde(rename = "preMarket")]
    pre: WireSlot,
    #[serde(rename = "regularMarket")]
    regular: WireSlot,
    #[serde(rename = "afterMarket")]
    after: WireSlot,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireKrDay {
    date: Option<String>,
    integrated: Option<JsonObject<WireIntegrated>>,
}

impl WireKrDay {
    fn into_day(self) -> Option<KrMarketDay> {
        Some(KrMarketDay {
            date: filled(self.date)?,
            integrated: self.integrated.map(|JsonObject(hours)| IntegratedHours {
                pre: hours.pre.map(Session::from),
                regular: hours.regular.map(Session::from),
                after: hours.after.map(Session::from),
            }),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireKrCalendar {
    today: Option<JsonObject<WireKrDay>>,
    previous_business_day: Option<JsonObject<WireKrDay>>,
    next_business_day: Option<JsonObject<WireKrDay>>,
}

impl Validate for WireKrCalendar {
    type Output = KrMarketCalendar;

    fn validate(self) -> Result<KrMarketCalendar, &'static str> {
        let day =
            |slot: Option<JsonObject<WireKrDay>>| slot.and_then(|JsonObject(day)| day.into_day());
        (|| {
            Some(KrMarketCalendar {
                today: day(self.today)?,
                previous_business_day: day(self.previous_business_day)?,
                next_business_day: day(self.next_business_day)?,
            })
        })()
        .ok_or("required date is empty")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireUsDay {
    date: Option<String>,
    day_market: WireSlot,
    pre_market: WireSlot,
    regular_market: WireSlot,
    after_market: WireSlot,
}

impl WireUsDay {
    fn into_day(self) -> Option<UsMarketDay> {
        Some(UsMarketDay {
            date: filled(self.date)?,
            day_market: self.day_market.map(Session::from),
            pre_market: self.pre_market.map(Session::from),
            regular_market: self.regular_market.map(Session::from),
            after_market: self.after_market.map(Session::from),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireUsCalendar {
    today: Option<JsonObject<WireUsDay>>,
    previous_business_day: Option<JsonObject<WireUsDay>>,
    next_business_day: Option<JsonObject<WireUsDay>>,
}

impl Validate for WireUsCalendar {
    type Output = UsMarketCalendar;

    fn validate(self) -> Result<UsMarketCalendar, &'static str> {
        let day =
            |slot: Option<JsonObject<WireUsDay>>| slot.and_then(|JsonObject(day)| day.into_day());
        (|| {
            Some(UsMarketCalendar {
                today: day(self.today)?,
                previous_business_day: day(self.previous_business_day)?,
                next_business_day: day(self.next_business_day)?,
            })
        })()
        .ok_or("required date is empty")
    }
}
