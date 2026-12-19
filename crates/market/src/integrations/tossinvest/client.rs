use std::fmt;
use std::time::Duration;

use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE, HeaderMap, HeaderValue,
    USER_AGENT,
};
use reqwest::{Method, StatusCode, Url, redirect};
use std::fmt::Write as _;
use std::sync::{MutexGuard, PoisonError};

use chatbot_platform::jsonstrict::JsonObject;
use chatbot_platform::useragent::KAKAOTALK_ANDROID;
use time::OffsetDateTime;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use zeroize::Zeroizing;

use super::error::{
    ApiError, ClientError, DecodeError, Error, ErrorKind, InvalidRequest, TokenError,
    TransportError,
};
use super::limiter::{Limiters, header_seconds, header_text};
use super::operation::{ApiGroup, ReadOperation, TOKEN_PATH};
use super::query::{self, Query};
use super::types::{
    CandlePage, CandleRequest, KrMarketCalendar, ListFilter, ListedStock, Market, Price,
    SecurityType, StockInfo, StockStatus, UsMarketCalendar,
};
use super::wire::{
    self, ApiErrorResponse, Envelope, OAuthErrorResponse, Objects, TokenResponse, Validate,
    WireCandlePage, WireKrCalendar, WireListedStock, WirePrice, WireStockInfo, WireUsCalendar,
};
use super::{MAX_CANDLE_COUNT, MAX_RESPONSE_BYTES, MAX_SYMBOLS_PER_REQUEST};

pub const DEFAULT_BASE_URL: &str = "https://openapi.tossinvest.com";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TOKEN_TTL_SECONDS: i64 = 7 * 24 * 60 * 60;
const TOKEN_EXPIRY_MARGIN: Duration = Duration::from_mins(1);
const IDENTITY_ENCODING: &str = "identity";

#[derive(Clone, Debug, Default)]
pub struct ClientOptions {
    pub base_url: Option<String>,
    pub timeout: Option<Duration>,
}

pub struct Client {
    base: Url,
    http: reqwest::Client,
    token_form: Zeroizing<String>,
    limiters: Limiters,
    token: std::sync::Mutex<Option<AccessToken>>,
    fetching: Mutex<()>,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

struct AccessToken {
    header: HeaderValue,
    expires_at: Instant,
}

struct SecretBytes(Zeroizing<Vec<u8>>);

impl AsRef<[u8]> for SecretBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Copy)]
enum Endpoint {
    Token,
    Read(ReadOperation),
}

impl Endpoint {
    const fn path(self) -> &'static str {
        match self {
            Self::Token => TOKEN_PATH,
            Self::Read(operation) => operation.path(),
        }
    }

    const fn group(self) -> ApiGroup {
        match self {
            Self::Token => ApiGroup::OAuth,
            Self::Read(operation) => operation.group(),
        }
    }
}

struct Exchange<'a> {
    endpoint: Endpoint,
    query: Option<&'a str>,
    bearer: Option<&'a HeaderValue>,
}

struct RawResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Client {
    pub fn new(
        client_id: &str,
        client_secret: &str,
        options: &ClientOptions,
    ) -> Result<Self, ClientError> {
        let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(ClientError::MissingCredentials);
        }
        let base = base_url(options.base_url.as_deref())?;
        let timeout = options.timeout.unwrap_or(DEFAULT_TIMEOUT);
        if timeout.is_zero() {
            return Err(ClientError::Timeout);
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(redirect::Policy::none())
            .build()
            .map_err(ClientError::Http)?;
        let token_form = query::encode_secret(&mut [
            ("grant_type", "client_credentials"),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ]);
        Ok(Self {
            base,
            http,
            token_form,
            limiters: Limiters::official(),
            token: std::sync::Mutex::new(None),
            fetching: Mutex::new(()),
        })
    }

    pub async fn stocks(&self, symbols: &[&str]) -> Result<Vec<StockInfo>, Error> {
        let query = Query::default().with("symbols", encode_symbols(symbols)?);
        let items: Objects<WireStockInfo> = self.get(ReadOperation::Stocks, Some(query)).await?;
        validate_all(ReadOperation::Stocks, items)
    }

    pub async fn list_stocks(
        &self,
        market: Market,
        filter: ListFilter,
    ) -> Result<Vec<ListedStock>, Error> {
        let query = Query::default()
            .with("market", market.as_str())
            .with_optional("status", filter.status.map(StockStatus::as_str))
            .with_optional(
                "securityType",
                filter.security_type.map(SecurityType::as_str),
            )
            .with_optional(
                "commonShare",
                filter.common_share.map(|common| common.to_string()),
            );
        let items: Objects<WireListedStock> =
            self.get(ReadOperation::StocksAll, Some(query)).await?;
        validate_all(ReadOperation::StocksAll, items)
    }

    pub async fn prices(&self, symbols: &[&str]) -> Result<Vec<Price>, Error> {
        let query = Query::default().with("symbols", encode_symbols(symbols)?);
        let items: Objects<WirePrice> = self.get(ReadOperation::Prices, Some(query)).await?;
        validate_all(ReadOperation::Prices, items)
    }

    pub async fn candles(&self, request: &CandleRequest) -> Result<CandlePage, Error> {
        let symbol = request.symbol.trim();
        if !valid_symbol(symbol) {
            return Err(Error::Invalid(InvalidRequest::Symbol));
        }
        if !(1..=MAX_CANDLE_COUNT).contains(&request.count) {
            return Err(Error::Invalid(InvalidRequest::CandleCount));
        }
        let query = Query::default()
            .with("symbol", symbol)
            .with("interval", request.interval.as_str())
            .with("count", request.count.to_string())
            .with("adjusted", request.adjusted.to_string())
            .with_optional("before", request.before.map(rfc3339_nano));
        let JsonObject(page): JsonObject<WireCandlePage> =
            self.get(ReadOperation::Candles, Some(query)).await?;
        page.validate(usize::from(request.count))
            .map_err(|reason| Error::Validate {
                operation: ReadOperation::Candles.name(),
                reason,
            })
    }

    pub async fn kr_market_calendar(
        &self,
        date: Option<time::Date>,
    ) -> Result<KrMarketCalendar, Error> {
        let operation = ReadOperation::MarketCalendarKr;
        let JsonObject(calendar): JsonObject<WireKrCalendar> =
            self.get(operation, date.map(date_query)).await?;
        validate_one(operation, calendar)
    }

    pub async fn us_market_calendar(
        &self,
        date: Option<time::Date>,
    ) -> Result<UsMarketCalendar, Error> {
        let operation = ReadOperation::MarketCalendarUs;
        let JsonObject(calendar): JsonObject<WireUsCalendar> =
            self.get(operation, date.map(date_query)).await?;
        validate_one(operation, calendar)
    }

    async fn get<W: serde::de::DeserializeOwned>(
        &self,
        operation: ReadOperation,
        query: Option<Query>,
    ) -> Result<W, Error> {
        let query = query.map(Query::encode);
        let name = operation.name();
        let token = self.token(name).await?;
        let mut response = self.read(operation, query.as_deref(), &token).await?;
        if response.status == StatusCode::UNAUTHORIZED {
            self.invalidate(&token);
            let token = self.token(name).await?;
            response = self.read(operation, query.as_deref(), &token).await?;
        }
        if response.status != StatusCode::OK {
            return Err(Error::Api(api_error(name, &response)));
        }
        match wire::decode::<Envelope<W>>(&response.body) {
            Ok(Some(Envelope {
                result: Some(result),
            })) => Ok(result),
            Ok(_) => Err(Error::Decode {
                operation: name,
                source: DecodeError::MissingResult,
            }),
            Err(error) => Err(Error::Decode {
                operation: name,
                source: DecodeError::Json(error),
            }),
        }
    }

    async fn read(
        &self,
        operation: ReadOperation,
        query: Option<&str>,
        token: &HeaderValue,
    ) -> Result<RawResponse, Error> {
        let exchange = Exchange {
            endpoint: Endpoint::Read(operation),
            query,
            bearer: Some(token),
        };
        self.execute(&exchange)
            .await
            .map_err(|source| Error::Transport {
                operation: operation.name(),
                source,
            })
    }

    async fn token(&self, operation: &'static str) -> Result<HeaderValue, Error> {
        if let Some(value) = self.current_token() {
            return Ok(value);
        }
        let _fetching = self.fetching.lock().await;
        if let Some(value) = self.current_token() {
            return Ok(value);
        }
        let fresh = self
            .fetch_token()
            .await
            .map_err(|source| Error::Token { operation, source })?;
        let header = fresh.header.clone();
        *self.cached_token() = Some(fresh);
        Ok(header)
    }

    fn current_token(&self) -> Option<HeaderValue> {
        let now = Instant::now();
        self.cached_token()
            .as_ref()
            .filter(|token| now < token.expires_at)
            .map(|token| token.header.clone())
    }

    fn cached_token(&self) -> MutexGuard<'_, Option<AccessToken>> {
        self.token.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn invalidate(&self, used: &HeaderValue) {
        let mut cached = self.cached_token();
        if cached.as_ref().is_some_and(|token| token.header == *used) {
            *cached = None;
        }
    }

    async fn fetch_token(&self) -> Result<AccessToken, TokenError> {
        let exchange = Exchange {
            endpoint: Endpoint::Token,
            query: None,
            bearer: None,
        };
        let response = self
            .execute(&exchange)
            .await
            .map_err(TokenError::Transport)?;
        if response.status != StatusCode::OK {
            return Err(TokenError::Api(oauth_error(&response)));
        }
        let decoded = wire::decode::<TokenResponse>(&response.body).map_err(TokenError::Decode)?;
        access_token(decoded, Instant::now()).map_err(TokenError::Invalid)
    }

    async fn execute(&self, exchange: &Exchange<'_>) -> Result<RawResponse, TransportError> {
        let limiter = self.limiters.get(exchange.endpoint.group());
        limiter.acquire().await.map_err(TransportError::Throttled)?;
        let request = self.request(exchange).map_err(TransportError::Build)?;
        let response = self
            .http
            .execute(request)
            .await
            .map_err(TransportError::Execute)?;
        limiter.observe(response.status(), response.headers());
        let status = response.status();
        let headers = response.headers().clone();
        let body = match header_text(&headers, CONTENT_ENCODING.as_str()).map(str::trim) {
            Some(encoding) if !encoding.eq_ignore_ascii_case(IDENTITY_ENCODING) => {
                if status == StatusCode::OK {
                    return Err(TransportError::UnsupportedEncoding(encoding.to_owned()));
                }
                Bytes::new()
            }
            _ => read_limited(response).await?,
        };
        Ok(RawResponse {
            status,
            headers,
            body,
        })
    }

    fn request(&self, exchange: &Exchange<'_>) -> Result<reqwest::Request, reqwest::Error> {
        let mut url = self.base.clone();
        let path = format!(
            "{}{}",
            self.base.path().trim_end_matches('/'),
            exchange.endpoint.path()
        );
        url.set_path(&path);
        url.set_query(exchange.query.filter(|query| !query.is_empty()));
        let method = match exchange.endpoint {
            Endpoint::Token => Method::POST,
            Endpoint::Read(_) => Method::GET,
        };
        let mut builder = self
            .http
            .request(method, url)
            .header(ACCEPT, "application/json")
            .header(ACCEPT_ENCODING, IDENTITY_ENCODING)
            .header(USER_AGENT, KAKAOTALK_ANDROID);
        if matches!(exchange.endpoint, Endpoint::Token) {
            let body = Bytes::from_owner(SecretBytes(Zeroizing::new(
                self.token_form.as_bytes().to_vec(),
            )));
            builder = builder
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(body);
        }
        if let Some(header) = exchange.bearer {
            builder = builder.header(AUTHORIZATION, header.clone());
        }
        builder.build()
    }
}

fn base_url(raw: Option<&str>) -> Result<Url, ClientError> {
    let raw = raw
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or(DEFAULT_BASE_URL);
    let mut url = Url::parse(raw).map_err(|_| ClientError::InvalidBaseUrl)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err(ClientError::InvalidBaseUrl);
    }
    let path = url.path().trim_end_matches('/').to_owned();
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

async fn read_limited(response: reqwest::Response) -> Result<Bytes, TransportError> {
    httputil::read_limited(
        http::Response::from(response).into_body(),
        MAX_RESPONSE_BYTES,
    )
    .await
    .map_err(|error| match error {
        httputil::ReadError::TooLarge { .. } => TransportError::BodyTooLarge,
        httputil::ReadError::Body(error) => TransportError::ReadBody(error),
    })
}

fn access_token(decoded: Option<TokenResponse>, now: Instant) -> Result<AccessToken, &'static str> {
    const INVALID: &str = "required field is invalid";
    let token = decoded.ok_or(INVALID)?;
    let value = token
        .access_token
        .filter(|value| !value.is_empty())
        .map(Zeroizing::new)
        .ok_or(INVALID)?;
    let bearer = token
        .token_type
        .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"));
    let seconds = token
        .expires_in
        .filter(|seconds| *seconds > 0)
        .ok_or(INVALID)?;
    if !bearer {
        return Err(INVALID);
    }
    if seconds > MAX_TOKEN_TTL_SECONDS {
        return Err("expires_in is too large");
    }
    let ttl = Duration::from_secs(seconds.unsigned_abs());
    let margin = TOKEN_EXPIRY_MARGIN.min(ttl / 10);
    let mut raw = Zeroizing::new(Vec::with_capacity("Bearer ".len() + value.len()));
    raw.extend_from_slice(b"Bearer ");
    raw.extend_from_slice(value.as_bytes());
    let mut header =
        HeaderValue::from_maybe_shared(Bytes::from_owner(SecretBytes(raw))).map_err(|_| INVALID)?;
    header.set_sensitive(true);
    Ok(AccessToken {
        header,
        expires_at: now + ttl.saturating_sub(margin),
    })
}

fn oauth_error(response: &RawResponse) -> ApiError {
    let decoded = wire::decode::<OAuthErrorResponse>(&response.body)
        .ok()
        .flatten()
        .unwrap_or_default();
    ApiError {
        operation: "oauth2_token",
        kind: ErrorKind::for_status(response.status),
        status: response.status,
        code: decoded.error.filter(|code| !code.is_empty()),
        request_id: request_id_header(&response.headers),
        retry_after: header_seconds(&response.headers, "retry-after"),
    }
}

fn api_error(operation: &'static str, response: &RawResponse) -> ApiError {
    let body = wire::decode::<ApiErrorResponse>(&response.body)
        .ok()
        .flatten()
        .unwrap_or_default()
        .error
        .map(|JsonObject(body)| body);
    let (request_id, code) = body.map_or((None, None), |body| (body.request_id, body.code));
    ApiError {
        operation,
        kind: ErrorKind::for_status(response.status),
        status: response.status,
        code: code.filter(|code| !code.is_empty()),
        request_id: request_id
            .filter(|id| !id.is_empty())
            .or_else(|| request_id_header(&response.headers)),
        retry_after: header_seconds(&response.headers, "retry-after"),
    }
}

fn request_id_header(headers: &HeaderMap) -> Option<String> {
    header_text(headers, "x-request-id")
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn validate_all<W: Validate>(
    operation: ReadOperation,
    items: Objects<W>,
) -> Result<Vec<W::Output>, Error> {
    items
        .into_iter()
        .map(|JsonObject(item)| validate_one(operation, item))
        .collect()
}

fn validate_one<W: Validate>(operation: ReadOperation, item: W) -> Result<W::Output, Error> {
    item.validate().map_err(|reason| Error::Validate {
        operation: operation.name(),
        reason,
    })
}

fn date_query(date: time::Date) -> Query {
    Query::default().with(
        "date",
        format!(
            "{:04}-{:02}-{:02}",
            date.year(),
            u8::from(date.month()),
            date.day()
        ),
    )
}

fn encode_symbols(symbols: &[&str]) -> Result<String, Error> {
    if symbols.is_empty() || symbols.len() > MAX_SYMBOLS_PER_REQUEST {
        return Err(Error::Invalid(InvalidRequest::SymbolCount));
    }
    let trimmed: Vec<&str> = symbols.iter().map(|symbol| symbol.trim()).collect();
    if !trimmed.iter().all(|symbol| valid_symbol(symbol)) {
        return Err(Error::Invalid(InvalidRequest::Symbol));
    }
    Ok(trimmed.join(","))
}

pub(super) fn valid_symbol(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

pub(super) fn rfc3339_nano(value: OffsetDateTime) -> String {
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second()
    );
    let nanos = value.nanosecond();
    if nanos != 0 {
        let fraction = format!("{nanos:09}");
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    let offset = value.offset();
    if offset.is_utc() {
        text.push('Z');
        return text;
    }
    let (hours, minutes, _) = offset.as_hms();
    let sign = if offset.is_negative() { '-' } else { '+' };
    let _ = write!(
        text,
        "{sign}{:02}:{:02}",
        hours.unsigned_abs(),
        minutes.unsigned_abs()
    );
    text
}
