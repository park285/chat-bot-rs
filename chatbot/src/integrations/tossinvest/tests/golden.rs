use super::responder::{CLIENT_ID, CLIENT_KEY, Reply, Responder};
use crate::integrations::tossinvest::{ListFilter, Market};
use crate::platform::useragent::KAKAOTALK_ANDROID;

#[tokio::test]
async fn tossinvest_client_enforces_token_and_api_header_contracts() {
    let token_reply = Reply::json(
        200,
        r#"{"access_token":"tok-1","token_type":"Bearer","expires_in":3600}"#,
    );
    let stocks_reply = Reply::json(
        200,
        r#"{"result":[{"symbol":"005930","name":"삼성전자","securityType":"STOCK","isCommonShare":true,"isinCode":"KR7005930003"}]}"#,
    );
    let responder = Responder::start(vec![token_reply], vec![stocks_reply]).await;
    let client = responder.client();
    let stocks = client
        .list_stocks(Market::Kospi, ListFilter::default())
        .await
        .expect("list stocks");
    assert_eq!(stocks.len(), 1);
    assert_eq!(stocks[0].symbol, "005930");
    assert_eq!(stocks[0].name, "삼성전자");

    let requests = responder.requests();
    assert_eq!(requests.len(), 2);
    let token_req = requests
        .iter()
        .find(|r| r.is_token())
        .expect("token request");
    assert_eq!(token_req.header("accept"), Some("application/json"));
    assert_eq!(token_req.header("accept-encoding"), Some("identity"));
    assert_eq!(token_req.header("user-agent"), Some(KAKAOTALK_ANDROID));
    assert_eq!(
        token_req.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        token_req.body,
        format!("client_id={CLIENT_ID}&client_secret={CLIENT_KEY}&grant_type=client_credentials")
    );

    let api_req = requests
        .iter()
        .find(|r| !r.is_token())
        .expect("api request");
    assert_eq!(api_req.header("authorization"), Some("Bearer tok-1"));
    assert_eq!(api_req.header("content-type"), None);
    assert_eq!(api_req.header("user-agent"), Some(KAKAOTALK_ANDROID));
}

#[tokio::test]
async fn stock_card_source_selects_the_requested_symbol_and_preserves_daily_query_settings() {
    use crate::bot::stock::{CatalogSource, DailyHistory, MarketData};
    use crate::market::{Code, Currency};
    let replies = [
        r#"{"result":[{"symbol":"TEST","name":"예제","securityType":"STOCK","isCommonShare":true,"isinCode":"ID"}]}"#,
        r#"{"result":[{"symbol":"test","name":"예제","englishName":"Sample","isinCode":"ID","market":"NASDAQ","securityType":"STOCK","isCommonShare":true,"status":"ACTIVE","currency":"USD","sharesOutstanding":"100"}]}"#,
        r#"{"result":[{"symbol":"OTHER","lastPrice":"1","currency":"USD"},{"symbol":"test","lastPrice":"2.40","currency":"USD"}]}"#,
        r#"{"result":[{"symbol":"OTHER","lastPrice":"1","currency":"USD"}]}"#,
        r#"{"result":{"candles":[]}}"#,
    ].map(|payload| Reply::json(200, payload));
    let token = Reply::json(
        200,
        r#"{"access_token":"fixture","token_type":"Bearer","expires_in":3600}"#,
    );
    let responder = Responder::start(vec![token], Vec::from(replies)).await;
    let client = responder.client();
    let listings = CatalogSource::list_stocks(&client, Market::Nasdaq)
        .await
        .expect("catalog");
    assert_eq!(listings[0].symbol, "TEST");
    let instrument = client
        .instrument("TEST")
        .await
        .expect("instrument")
        .expect("found");
    assert_eq!(instrument.name, "예제");
    assert_eq!(instrument.market, Code::Known(Market::Nasdaq));
    assert_eq!(instrument.shares_outstanding, "100");
    let price = client.price("TEST").await.expect("price").expect("found");
    assert_eq!(price.last_price, "2.40");
    assert_eq!(price.currency, Code::Known(Currency::Usd));
    assert_eq!(client.price("TEST").await.expect("missing"), None);
    let request = DailyHistory {
        symbol: "TEST".to_owned(),
        count: 200,
        before: None,
    };
    client.adjusted_daily(request).await.expect("history");
    let requests = responder.requests();
    assert_eq!(requests.len(), 6);
    assert!(requests[1].line.contains("status=ACTIVE"));
    assert!(requests[5].line.contains("interval=1d"));
    assert!(requests[5].line.contains("adjusted=true"));
    assert!(requests[5].line.contains("count=200"));
}

fn market_calendar(today: &str) -> Reply {
    let calendar = format!(
        r#"{{"result":{{"today":{today},"previousBusinessDay":{{"date":"2026-12-14"}},"nextBusinessDay":{{"date":"2026-12-16"}}}}}}"#
    );
    Reply::json(200, &calendar)
}

#[tokio::test]
async fn market_calendars_preserve_session_times_and_missing_domestic_hours() {
    use crate::bot::stock::{MarketData, TradingDay};
    let replies = vec![
        market_calendar(
            r#"{"date":"2026-12-15","dayMarket":{"startTime":"2026-12-15T01:00:00Z"},"preMarket":{"startTime":"2026-12-15T09:00:00Z"},"regularMarket":{"endTime":"2026-12-15T21:00:00Z"},"afterMarket":{"endTime":"2026-12-16T01:00:00Z"}}"#,
        ),
        market_calendar(
            r#"{"date":"2026-12-15","integrated":{"preMarket":{"startTime":"2026-12-15T08:00:00+09:00"},"regularMarket":{"startTime":"2026-12-15T09:00:00+09:00"},"afterMarket":{"endTime":"2026-12-15T20:00:00+09:00"}}}"#,
        ),
        market_calendar(r#"{"date":"2026-12-15"}"#),
    ];
    let responder = Responder::start(vec![], replies).await;
    let client = responder.client();
    let us = client.trading_day(Market::Nyse).await.expect("US");
    assert_eq!(us.day.expect("session").start.expect("start").hour(), 1);
    assert_eq!(us.pre.expect("session").start.expect("start").hour(), 9);
    assert_eq!(us.regular.expect("session").end.expect("end").hour(), 21);
    assert_eq!(us.after.expect("session").end.expect("end").day(), 16);
    let kr = client.trading_day(Market::Kospi).await.expect("KR");
    assert_eq!(kr.day, None);
    assert_eq!(kr.pre.expect("session").start.expect("start").hour(), 8);
    assert_eq!(kr.regular.expect("session").start.expect("start").hour(), 9);
    assert_eq!(kr.after.expect("session").end.expect("end").hour(), 20);
    let closed = client.trading_day(Market::Kosdaq).await.expect("closed");
    assert_eq!(closed, TradingDay::default());
    let requests = responder.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[1].line, "GET /api/v1/market-calendar/US");
    assert_eq!(requests[2].line, "GET /api/v1/market-calendar/KR");
    assert_eq!(requests[3].line, requests[2].line);
}
