use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration as StdDuration;

use reqwest::StatusCode;
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};
use tiny_skia::Pixmap;

use super::support::{CatalogStub, catalog_failure, listed, resolver};
use crate::bot::stock::decimal::{self, MAX_DECIMAL_BYTES};
use crate::bot::stock::market_state::{SessionSlot, state_at};
use crate::bot::stock::render::{mini_chart_label, price_range_label};
use crate::bot::stock::{
    AmbiguousError, CandleError, CardGenerator, DecimalError, Failure, GenerateError, MarketData,
    MarketState, Renderer, Resolution, ResolveError, SessionError, SnapshotBuilder, SnapshotError,
    SymbolResolver,
};
use crate::integrations::tossinvest::{
    self, ApiError, Candle, CandlePage, CandleRequest, Code, Currency, ErrorKind, IntegratedHours,
    KrMarketCalendar, KrMarketDay, Market, Price, SecurityType, Session, StockInfo, StockStatus,
    Throttled, TransportError, UsMarketCalendar,
};

fn kst() -> UtcOffset {
    UtcOffset::from_hms(9, 0, 0).expect("KST offset is valid")
}

fn now() -> OffsetDateTime {
    Date::from_calendar_date(2026, Month::August, 28)
        .expect("fixture date is valid")
        .with_time(Time::from_hms(20, 0, 0).expect("fixture time is valid"))
        .assume_offset(kst())
}

fn session(start: OffsetDateTime, end: OffsetDateTime) -> Session {
    Session {
        start: Some(start),
        auction_start: None,
        auction_end: None,
        end: Some(end),
    }
}

struct Fixed(Result<Resolution, ResolveError>);

impl SymbolResolver for Fixed {
    fn resolve(
        &self,
        _query: &str,
    ) -> impl Future<Output = Result<Resolution, ResolveError>> + Send {
        let result = self.0.clone();
        async move { result }
    }
}

fn samsung() -> Fixed {
    Fixed(Ok(Resolution {
        symbol: "005930".to_owned(),
        name: String::new(),
        market: Market::Kospi,
    }))
}

struct MarketStub {
    stock: StockInfo,
    price: Price,
    pages: Vec<CandlePage>,
    requests: Mutex<Vec<CandleRequest>>,
}

impl MarketStub {
    fn new(pages: Vec<CandlePage>) -> Arc<Self> {
        let price = Price {
            symbol: "005930".to_owned(),
            timestamp: Some(now()),
            last_price: "256500".to_owned(),
            currency: Code::Known(Currency::Krw),
        };
        Self::listing(stock(), price, pages)
    }

    fn listing(stock: StockInfo, price: Price, pages: Vec<CandlePage>) -> Arc<Self> {
        Arc::new(Self {
            stock,
            price,
            pages,
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<CandleRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn stock() -> StockInfo {
    StockInfo {
        symbol: "005930".to_owned(),
        name: "삼성전자".to_owned(),
        english_name: "Samsung Electronics".to_owned(),
        isin_code: "KR7005930003".to_owned(),
        market: Code::Known(Market::Kospi),
        security_type: Code::Known(SecurityType::Stock),
        is_common_share: true,
        status: Code::Known(StockStatus::Active),
        currency: Code::Known(Currency::Krw),
        list_date: None,
        delist_date: None,
        shares_outstanding: "5000000".to_owned(),
        leverage_factor: None,
        korean_market_detail: None,
    }
}

fn calendar() -> KrMarketCalendar {
    let at = now();
    let hours = IntegratedHours {
        pre: Some(session(at - Duration::hours(4), at - Duration::hours(3))),
        regular: Some(session(at - Duration::hours(1), at + Duration::hours(1))),
        after: Some(session(at + Duration::hours(2), at + Duration::hours(3))),
    };
    KrMarketCalendar {
        today: KrMarketDay {
            date: "2026-08-28".to_owned(),
            integrated: Some(hours),
        },
        ..KrMarketCalendar::default()
    }
}

impl MarketData for MarketStub {
    fn stocks(
        &self,
        _symbol: &str,
    ) -> impl Future<Output = Result<Vec<StockInfo>, tossinvest::Error>> + Send {
        std::future::ready(Ok(vec![self.stock.clone()]))
    }

    fn prices(
        &self,
        _symbol: &str,
    ) -> impl Future<Output = Result<Vec<Price>, tossinvest::Error>> + Send {
        std::future::ready(Ok(vec![self.price.clone()]))
    }

    fn candles(
        &self,
        request: CandleRequest,
    ) -> impl Future<Output = Result<CandlePage, tossinvest::Error>> + Send {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let page = self.pages.get(requests.len()).cloned();
        requests.push(request);
        async move { page.ok_or_else(catalog_failure) }
    }

    fn kr_calendar(
        &self,
    ) -> impl Future<Output = Result<KrMarketCalendar, tossinvest::Error>> + Send {
        std::future::ready(Ok(calendar()))
    }

    fn us_calendar(
        &self,
    ) -> impl Future<Output = Result<UsMarketCalendar, tossinvest::Error>> + Send {
        std::future::ready(Ok(UsMarketCalendar::default()))
    }
}

type CandleCase = (fn(&mut Candle), fn(&CandleError) -> bool);

fn fixtures(start: i64, count: i64) -> Vec<Candle> {
    let base = Date::from_calendar_date(2025, Month::January, 1)
        .expect("fixture date is valid")
        .midnight()
        .assume_utc();
    (start..start + count)
        .map(|day| {
            let value = 100_000 + day;
            Candle {
                timestamp: base + Duration::days(day),
                open_price: value.to_string(),
                high_price: (value + 10).to_string(),
                low_price: (value - 10).to_string(),
                close_price: (value + 5).to_string(),
                volume: (value * 10).to_string(),
                currency: Code::Known(Currency::Krw),
            }
        })
        .collect()
}

fn page(candles: Vec<Candle>, next_before: Option<OffsetDateTime>) -> CandlePage {
    CandlePage {
        candles,
        next_before,
    }
}

fn builder(data: &Arc<MarketStub>) -> SnapshotBuilder<Fixed, Arc<MarketStub>> {
    SnapshotBuilder::new(samsung(), Arc::clone(data)).with_clock(now)
}

async fn candle_failure(pages: Vec<CandlePage>) -> CandleError {
    match builder(&MarketStub::new(pages)).build("삼성전자").await {
        Err(SnapshotError::Candles(error)) => error,
        other => panic!("expected candle failure, got {other:?}"),
    }
}

#[tokio::test]
async fn snapshot_spans_inclusive_pages_and_keeps_the_last_253_candles() {
    let first = fixtures(113, 200);
    let next = first[0].timestamp;
    let mut second = fixtures(0, 114);
    second.push(first[0].clone());
    let data = MarketStub::new(vec![page(first, Some(next)), page(second, None)]);
    let built = builder(&data)
        .build("삼성전자")
        .await
        .expect("snapshot builds");
    let card = built.parts();
    assert_eq!(
        (card.symbol.as_str(), card.currency, card.price),
        ("005930", Currency::Krw, 256_500.0)
    );
    assert_eq!(card.candles.len(), 253);
    assert!(
        card.candles
            .windows(2)
            .all(|pair| pair[0].time < pair[1].time)
    );
    let change = card.change.expect("previous close is known");
    assert!((change.previous_close - card.candles[card.candles.len() - 2].close).abs() < 1e-9);
    assert!((change.change - (card.price - change.previous_close)).abs() < 1e-9);
    assert_eq!(card.market_state, MarketState::Regular);
    assert_eq!(card.market_cap, "1282500000000");
    let requests = data.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!((requests[0].before, requests[1].before), (None, Some(next)));
    assert!(
        requests
            .iter()
            .all(|request| request.count == 200 && request.adjusted)
    );
}

#[tokio::test]
async fn a_full_year_of_candles_yields_an_annual_return_and_renders() {
    let first = fixtures(53, 200);
    let next = first[0].timestamp;
    let data = MarketStub::new(vec![page(first, Some(next)), page(fixtures(0, 53), None)]);
    let built = builder(&data)
        .build("삼성전자")
        .await
        .expect("snapshot builds");
    assert_eq!(built.parts().candles.len(), 253);
    assert!(built.parts().returns.year.is_some());
    let png = Renderer::new()
        .expect("fonts load")
        .render(&built)
        .expect("card renders");
    assert!(Pixmap::decode_png(&png).is_ok());
}

#[tokio::test]
async fn conflicting_duplicate_candles_are_rejected() {
    let first = fixtures(112, 200);
    let next = first[0].timestamp;
    let mut second = fixtures(0, 113);
    let mut conflict = first[0].clone();
    conflict.volume = "1".to_owned();
    second.push(conflict);
    let error = candle_failure(vec![page(first, Some(next)), page(second, None)]).await;
    assert!(
        matches!(error, CandleError::Conflict(at) if at == next),
        "{error}"
    );
}

#[tokio::test]
async fn invalid_candle_values_are_rejected() {
    let cases: [CandleCase; 4] = [
        (
            |candle| candle.open_price = "NaN".to_owned(),
            |error| matches!(error, CandleError::Decimal(_, DecimalError::NotDecimal)),
        ),
        (
            |candle| candle.low_price = "999999".to_owned(),
            |error| matches!(error, CandleError::InvalidRange),
        ),
        (
            |candle| candle.volume = "-1".to_owned(),
            |error| matches!(error, CandleError::NegativeVolume),
        ),
        (
            |candle| candle.currency = Code::Known(Currency::Usd),
            |error| matches!(error, CandleError::CurrencyMismatch),
        ),
    ];
    for (mutate, expected) in cases {
        let mut candles = fixtures(0, 253);
        mutate(&mut candles[10]);
        let error = candle_failure(vec![page(candles, None)]).await;
        assert!(expected(&error), "{error}");
    }
}

#[tokio::test]
async fn empty_or_stalled_pagination_is_rejected() {
    assert!(matches!(
        candle_failure(vec![CandlePage::default()]).await,
        CandleError::Insufficient
    ));
    let candles = fixtures(0, 100);
    let next = candles[0].timestamp;
    let stalled = vec![page(candles.clone(), Some(next)), page(candles, Some(next))];
    assert!(matches!(
        candle_failure(stalled).await,
        CandleError::NotAdvancing
    ));
}

#[tokio::test]
async fn pagination_stops_at_the_page_limit() {
    let pages: Vec<CandlePage> = (0..5)
        .map(|index| {
            let candles = fixtures(1_000 - index * 10, 10);
            let next = candles[0].timestamp;
            page(candles, Some(next))
        })
        .collect();
    assert!(matches!(
        candle_failure(pages).await,
        CandleError::PageLimit
    ));
}

fn base() -> OffsetDateTime {
    Date::from_calendar_date(2026, Month::August, 28)
        .expect("fixture date is valid")
        .with_time(Time::from_hms(8, 0, 0).expect("fixture time is valid"))
        .assume_offset(kst())
}

fn hours(start: i64, end: i64) -> Session {
    session(
        base() + Duration::hours(start),
        base() + Duration::hours(end),
    )
}

#[test]
fn market_state_covers_every_session_and_holidays() {
    let sessions: [SessionSlot; 4] = [
        (MarketState::Day, Some(hours(1, 2))),
        (MarketState::Pre, Some(hours(2, 3))),
        (MarketState::Regular, Some(hours(3, 4))),
        (MarketState::After, Some(hours(4, 5))),
    ];
    let expected = [
        (0, MarketState::BeforeOpen),
        (90, MarketState::Day),
        (150, MarketState::Pre),
        (210, MarketState::Regular),
        (270, MarketState::After),
        (360, MarketState::Closed),
    ];
    for (minutes, state) in expected {
        assert_eq!(
            state_at(base() + Duration::minutes(minutes), &sessions),
            Ok(state),
            "{minutes}"
        );
    }
    assert_eq!(state_at(base(), &[]), Ok(MarketState::Closed));
}

#[test]
fn market_state_rejects_invalid_overlapping_gapped_and_non_kst_sessions() {
    let at = base() + Duration::minutes(90);
    let empty = [(MarketState::Regular, Some(hours(0, 0)))];
    assert!(matches!(
        state_at(base(), &empty),
        Err(SessionError::InvalidRange(_))
    ));
    let overlap = [
        (MarketState::Pre, Some(hours(0, 2))),
        (MarketState::Regular, Some(hours(1, 3))),
    ];
    assert_eq!(state_at(at, &overlap), Err(SessionError::Overlap));
    let gap = [
        (MarketState::Pre, Some(hours(0, 1))),
        (MarketState::Regular, Some(hours(2, 3))),
    ];
    assert_eq!(state_at(at, &gap), Err(SessionError::Gap));
    let utc = Some(session(
        base().to_offset(UtcOffset::UTC),
        (base() + Duration::hours(1)).to_offset(UtcOffset::UTC),
    ));
    assert!(matches!(
        state_at(base(), &[(MarketState::Regular, utc)]),
        Err(SessionError::NotKst(_))
    ));
}

#[test]
fn decimals_keep_exact_values() {
    let tenth = decimal::parse("0.1", true).expect("0.1 is a decimal");
    assert!((tenth.value - 0.1).abs() < 1e-12);
    let ten = decimal::parse("10", true).expect("10 is a decimal");
    assert_eq!(tenth.exact.truncated_product(&ten.exact), "1");
    let huge = decimal::parse(&"9".repeat(MAX_DECIMAL_BYTES), false).expect("64 nines parse");
    assert_eq!(huge.exact.truncated_product(&huge.exact).len(), 128);
}

#[test]
fn decimals_reject_other_forms_and_oversized_text() {
    for invalid in ["", "NaN", "Inf", "1e3", "1/2", "+-1", "0x10"] {
        assert!(decimal::parse(invalid, true).is_err(), "{invalid}");
    }
    assert_eq!(
        decimal::parse("0", true).err(),
        Some(DecimalError::NotPositive)
    );
    assert!(decimal::parse(&"9".repeat(MAX_DECIMAL_BYTES), true).is_ok());
    assert_eq!(
        decimal::parse(&"9".repeat(MAX_DECIMAL_BYTES + 1), true).err(),
        Some(DecimalError::TooLong)
    );
}

fn provider_class(kind: ErrorKind, status: StatusCode) -> (&'static str, &'static str) {
    let api = ApiError {
        operation: "stocks",
        kind,
        status,
        code: None,
        request_id: None,
        retry_after: StdDuration::ZERO,
    };
    let failure = GenerateError::Snapshot(SnapshotError::Stock(tossinvest::Error::Api(api)));
    let classified = failure.failure();
    (classified.class(), classified.message_key())
}

#[test]
fn provider_failures_map_to_classes_and_message_keys() {
    let table = [
        (
            ErrorKind::Forbidden,
            StatusCode::FORBIDDEN,
            "ip_forbidden",
            "bot.stock.ip_forbidden",
        ),
        (
            ErrorKind::RateLimited,
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "bot.stock.rate_limited",
        ),
        (
            ErrorKind::BadRequest,
            StatusCode::BAD_REQUEST,
            "provider_bad_request",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::Unauthorized,
            StatusCode::UNAUTHORIZED,
            "provider_unauthorized",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::NotFound,
            StatusCode::NOT_FOUND,
            "provider_not_found",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::Provider,
            StatusCode::BAD_GATEWAY,
            "provider_provider_error",
            "bot.stock.unavailable",
        ),
    ];
    for (kind, status, class, key) in table {
        assert_eq!(provider_class(kind, status), (class, key), "{kind:?}");
    }
}

#[test]
fn domain_failures_map_to_their_own_classes() {
    let throttled = tossinvest::Error::Transport {
        operation: "stocks",
        source: TransportError::Throttled(Throttled {
            wait: StdDuration::from_secs(120),
        }),
    };
    let ambiguous = AmbiguousError {
        query: "중복".to_owned(),
        candidates: Vec::new(),
        total: 2,
    };
    let table = [
        (SnapshotError::Resolve(ResolveError::NotFound), "not_found"),
        (SnapshotError::StockMissing, "not_found"),
        (
            SnapshotError::Candles(CandleError::Insufficient),
            "insufficient_data",
        ),
        (
            SnapshotError::Resolve(ResolveError::Ambiguous(ambiguous)),
            "ambiguous",
        ),
        (SnapshotError::Price(throttled), "rate_limited"),
        (
            SnapshotError::Stock(catalog_failure()),
            "provider_unavailable",
        ),
        (SnapshotError::CurrencyMismatch, "provider_unavailable"),
    ];
    for (error, class) in table {
        let failure = GenerateError::Snapshot(error);
        assert_eq!(failure.failure().class(), class, "{failure}");
    }
    assert_eq!(
        GenerateError::Snapshot(SnapshotError::Resolve(ResolveError::NotFound)).failure(),
        Failure::NotFound
    );
}

#[tokio::test]
async fn generator_renders_cards_for_concurrent_requests() {
    let first = fixtures(53, 200);
    let next = first[0].timestamp;
    let pages = vec![page(first, Some(next)), page(fixtures(0, 53), None)];
    let generators: Vec<_> = (0..3)
        .map(|_| {
            let builder =
                SnapshotBuilder::new(samsung(), MarketStub::new(pages.clone())).with_clock(now);
            CardGenerator::new(builder, Renderer::new().expect("fonts load"))
        })
        .collect();
    let cards: [_; 3] = tokio::join!(
        generators[0].generate("삼성전자"),
        generators[1].generate("삼성전자"),
        generators[2].generate("삼성전자")
    )
    .into();
    for png in cards {
        let image = Pixmap::decode_png(&png.expect("card generates")).expect("card is a PNG");
        assert_eq!((image.width(), image.height()), (880, 560));
    }
}

fn fixture_price(value: i64) -> f64 {
    f64::from(u32::try_from(value).expect("fixture price fits u32"))
}

#[tokio::test]
async fn short_complete_histories_build_with_the_indicators_they_support() {
    let renderer = Renderer::new().expect("fonts load");
    for count in [1, 2, 5, 6, 21, 22, 62, 63, 64, 100, 251, 252, 253] {
        let data = MarketStub::new(vec![page(fixtures(0, count), None)]);
        let built = builder(&data)
            .build("삼성전자")
            .await
            .expect("short history builds");
        let card = built.parts();
        let returns = card.returns;
        let present = [
            card.change.is_some(),
            returns.week.is_some(),
            returns.month.is_some(),
            returns.quarter.is_some(),
            returns.year.is_some(),
        ];
        assert_eq!(
            present,
            [count > 1, count > 5, count > 21, count > 63, count > 252],
            "{count}"
        );
        assert_eq!(
            card.period_high,
            fixture_price(100_000 + count + 9),
            "{count}"
        );
        assert_eq!(
            card.period_low,
            fixture_price(100_000 + (count - 252).max(0) - 10),
            "{count}"
        );
        let range = if count < 252 { "조회기간" } else { "52주" };
        assert_eq!(price_range_label(&card.candles), range, "{count}");
        let mini = mini_chart_label(&card.candles);
        let expected = if count < 63 {
            format!("{count}거래일")
        } else {
            "최근 3개월".to_owned()
        };
        assert!(mini.contains(&expected), "{count}: {mini}");
        let png = renderer.render(&built).expect("short history renders");
        assert_eq!(
            Pixmap::decode_png(&png).expect("card is a PNG").width(),
            880
        );
    }
}

#[tokio::test]
async fn incomplete_pagination_is_not_short_history() {
    let candles = fixtures(0, 10);
    let next = candles[0].timestamp;
    let failed = candle_failure(vec![page(candles.clone(), Some(next))]).await;
    assert!(matches!(failed, CandleError::Provider(_)), "{failed}");
    let forward = vec![
        page(candles.clone(), Some(next)),
        page(Vec::new(), Some(candles[1].timestamp)),
    ];
    let moved = candle_failure(forward).await;
    assert!(matches!(moved, CandleError::NotAdvancing), "{moved}");
}

fn adr_market(pages: Vec<CandlePage>) -> Arc<MarketStub> {
    let stock = StockInfo {
        symbol: "SKHY".to_owned(),
        name: "SK하이닉스 ADR".to_owned(),
        market: Code::Known(Market::Nasdaq),
        security_type: Code::Known(SecurityType::DepositaryReceipt),
        currency: Code::Known(Currency::Usd),
        ..stock()
    };
    let price = Price {
        symbol: "SKHY".to_owned(),
        timestamp: Some(now()),
        last_price: "35.61".to_owned(),
        currency: Code::Known(Currency::Usd),
    };
    MarketStub::listing(stock, price, pages)
}

#[tokio::test]
async fn adr_name_and_symbol_generate_short_history_cards() {
    let catalog = CatalogStub::new(vec![(
        Market::Nasdaq,
        vec![listed(
            "SKHY",
            "SK하이닉스 ADR",
            SecurityType::DepositaryReceipt,
            true,
        )],
    )]);
    let mut candles = fixtures(0, 50);
    for candle in &mut candles {
        candle.currency = Code::Known(Currency::Usd);
    }
    for query in ["하이닉스(ADR)", "SKHY"] {
        let builder = SnapshotBuilder::new(
            resolver(&catalog),
            adr_market(vec![page(candles.clone(), None)]),
        )
        .with_clock(now);
        let generator = CardGenerator::new(builder, Renderer::new().expect("fonts load"));
        let png = generator.generate(query).await.expect(query);
        assert_eq!(
            Pixmap::decode_png(&png).expect("card is a PNG").width(),
            880
        );
    }
}
