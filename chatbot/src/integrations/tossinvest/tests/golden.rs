use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime};
use tokio::task::JoinSet;

use super::responder::{CLIENT_ID, CLIENT_KEY, Reply, Request, Responder};
use crate::integrations::tossinvest::{
    CandleInterval, CandleRequest, Client, Error, IntegratedHours, KrMarketDay, ListFilter, Market,
    SecurityType, Session, StockInfo, StockStatus, TokenError, UsMarketDay,
};
use crate::platform::useragent::KAKAOTALK_ANDROID;

const GOLDEN: &str = include_str!("../testdata/golden.jsonl");

#[tokio::test]
async fn golden_cases_match_recorded_results_and_requests() {
    let mut cases = JoinSet::new();
    for line in GOLDEN.lines() {
        let row: Value = serde_json::from_str(line).expect("golden row is JSON");
        cases.spawn(check(row));
    }
    let mut failures = Vec::new();
    while let Some(outcome) = cases.join_next().await {
        failures.extend(outcome.expect("golden case task completes"));
    }
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} golden cases differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn replies(row: &Value, key: &str) -> Vec<Reply> {
    row[key]
        .as_array()
        .map_or_default(|items| items.iter().map(Reply::from_fixture).collect())
}

async fn check(row: Value) -> Option<String> {
    let responder = Responder::start(replies(&row, "token"), replies(&row, "api")).await;
    let client = responder.client();
    let actual = run(
        &client,
        row["op"].as_str().expect("golden op"),
        &row["args"],
    )
    .await;
    let requests = responder.requests();
    let mut lines: Vec<&str> = requests
        .iter()
        .map(|request| request.line.as_str())
        .collect();
    lines.sort_unstable();
    let expected: Vec<&str> = row["req"]
        .as_array()
        .expect("golden requests")
        .iter()
        .map(|line| line.as_str().expect("golden request line"))
        .collect();
    let headers = requests.iter().all(follows_header_contract);
    (actual != row["want"] || lines != expected || !headers).then(|| {
        format!(
            "case {}: result {actual} requests {lines:?} headers {headers}",
            row["id"]
        )
    })
}

fn follows_header_contract(request: &Request) -> bool {
    let common = request.header("accept") == Some("application/json")
        && request.header("accept-encoding") == Some("identity")
        && request.header("user-agent") == Some(KAKAOTALK_ANDROID);
    if request.is_token() {
        let form = format!(
            "client_id={CLIENT_ID}&client_secret={CLIENT_KEY}&grant_type=client_credentials"
        );
        return common
            && request.header("content-type") == Some("application/x-www-form-urlencoded")
            && request.header("authorization").is_none()
            && request.body == form;
    }
    common
        && request.header("content-type").is_none()
        && request
            .header("authorization")
            .is_some_and(|value| value.starts_with("Bearer "))
}

fn class(error: &Error) -> String {
    if let Some(api) = error.api_error() {
        return format!(
            "api:{}:{}:{}:{}:{}:{}",
            api.operation,
            api.kind.as_str(),
            api.status.as_u16(),
            api.code.as_deref().unwrap_or_default(),
            api.request_id.as_deref().unwrap_or_default(),
            api.retry_after.as_secs()
        );
    }
    match error {
        Error::Token {
            source: TokenError::Transport(_),
            ..
        }
        | Error::Transport { .. } => "transport",
        Error::Token { .. } => "token",
        Error::Decode { .. } => "decode",
        Error::Validate { .. } => "validate",
        Error::Invalid(_) => "invalid",
        Error::Api(_) => "api",
    }
    .to_owned()
}

fn outcome<T>(result: Result<T, Error>, render: impl FnOnce(T) -> Value) -> Value {
    result.map_or_else(|error| json!(class(&error)), render)
}

fn instant(value: Option<OffsetDateTime>) -> Value {
    value.map_or(Value::Null, |value| {
        let nanos = i64::try_from(value.unix_timestamp_nanos()).expect("fixture time fits i64");
        json!([nanos, value.offset().whole_seconds()])
    })
}

fn session(session: Option<Session>) -> Value {
    session.map_or(Value::Null, |session| {
        json!([
            instant(session.start),
            instant(session.auction_start),
            instant(session.auction_end),
            instant(session.end)
        ])
    })
}

fn kr_day(day: &KrMarketDay) -> Value {
    let hours = day.integrated.map(
        |IntegratedHours {
             pre,
             regular,
             after,
         }| { json!([session(pre), session(regular), session(after)]) },
    );
    json!([day.date, hours])
}

fn us_day(day: &UsMarketDay) -> Value {
    json!([
        day.date,
        session(day.day_market),
        session(day.pre_market),
        session(day.regular_market),
        session(day.after_market)
    ])
}

fn stock(stock: &StockInfo) -> Value {
    let detail = stock.korean_market_detail.map(|detail| {
        json!([
            detail.liquidation_trading,
            detail.nxt_supported,
            detail.krx_trading_suspended,
            detail.nxt_trading_suspended
        ])
    });
    json!([
        stock.symbol,
        stock.name,
        stock.english_name,
        stock.isin_code,
        stock.market.to_string(),
        stock.security_type.to_string(),
        stock.is_common_share,
        stock.status.to_string(),
        stock.currency.to_string(),
        stock.list_date,
        stock.delist_date,
        stock.shares_outstanding,
        stock.leverage_factor,
        detail
    ])
}

fn symbols(args: &Value) -> Vec<&str> {
    args["symbols"].as_array().map_or_default(|values| {
        values
            .iter()
            .map(|value| value.as_str().expect("symbol is text"))
            .collect()
    })
}

fn date(args: &Value) -> Option<Date> {
    let text = args["date"].as_str()?;
    let parts: Vec<u16> = text
        .split('-')
        .map(|part| part.parse().expect("date part is numeric"))
        .collect();
    let month =
        Month::try_from(u8::try_from(parts[1]).expect("month fits u8")).expect("month is valid");
    let day = u8::try_from(parts[2]).expect("day fits u8");
    Some(Date::from_calendar_date(i32::from(parts[0]), month, day).expect("fixture date is valid"))
}

fn candle_request(args: &Value) -> CandleRequest {
    let text = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
    CandleRequest {
        symbol: text("symbol"),
        interval: if text("interval") == "1m" {
            CandleInterval::Minute
        } else {
            CandleInterval::Day
        },
        count: u16::try_from(args["count"].as_u64().expect("candle count"))
            .expect("count fits u16"),
        before: args["before"].as_str().map(|value| {
            OffsetDateTime::parse(value, &Rfc3339).expect("fixture cursor is RFC 3339")
        }),
        adjusted: args["adjusted"].as_bool().expect("adjusted flag"),
    }
}

fn list_filter(args: &Value) -> ListFilter {
    ListFilter {
        status: args["status"]
            .as_str()
            .map(|value| StockStatus::parse(value).expect("fixture status")),
        security_type: args["securityType"]
            .as_str()
            .map(|value| SecurityType::parse(value).expect("fixture security type")),
        common_share: args["commonShare"].as_bool(),
    }
}

async fn list(client: &Client, args: &Value) -> Value {
    let market =
        Market::parse(args["market"].as_str().expect("fixture market")).expect("known market");
    outcome(
        client.list_stocks(market, list_filter(args)).await,
        |stocks| {
            stocks
                .iter()
                .map(|stock| {
                    json!([
                        stock.symbol,
                        stock.name,
                        stock.security_type.to_string(),
                        stock.is_common_share,
                        stock.isin_code
                    ])
                })
                .collect()
        },
    )
}

async fn candles(client: &Client, args: &Value) -> Value {
    outcome(client.candles(&candle_request(args)).await, |page| {
        let candles: Vec<Value> = page
            .candles
            .iter()
            .map(|candle| {
                json!([
                    instant(Some(candle.timestamp)),
                    candle.open_price,
                    candle.high_price,
                    candle.low_price,
                    candle.close_price,
                    candle.volume,
                    candle.currency.to_string()
                ])
            })
            .collect();
        json!({"candles": candles, "next": instant(page.next_before)})
    })
}

async fn count_stocks(client: &Client) -> Value {
    outcome(client.stocks(&["005930"]).await, |stocks| {
        json!(stocks.len())
    })
}

async fn prices(client: &Client, args: &Value) -> Value {
    outcome(client.prices(&symbols(args)).await, |prices| {
        prices
            .iter()
            .map(|price| {
                json!([
                    price.symbol,
                    instant(price.timestamp),
                    price.last_price,
                    price.currency.to_string()
                ])
            })
            .collect()
    })
}

async fn concurrent(client: &Client) -> Value {
    let calls = tokio::join!(
        count_stocks(client),
        count_stocks(client),
        count_stocks(client),
        count_stocks(client),
        count_stocks(client)
    );
    json!([calls.0, calls.1, calls.2, calls.3, calls.4])
}

async fn calendars(client: &Client, op: &str, args: &Value) -> Value {
    match op {
        "kr" => outcome(client.kr_market_calendar(date(args)).await, |calendar| {
            json!([
                kr_day(&calendar.today),
                kr_day(&calendar.previous_business_day),
                kr_day(&calendar.next_business_day)
            ])
        }),
        "us" => outcome(client.us_market_calendar(date(args)).await, |calendar| {
            json!([
                us_day(&calendar.today),
                us_day(&calendar.previous_business_day),
                us_day(&calendar.next_business_day)
            ])
        }),
        other => panic!("unknown golden op {other}"),
    }
}

async fn stocks(client: &Client, args: &Value) -> Value {
    outcome(client.stocks(&symbols(args)).await, |stocks| {
        stocks.iter().map(stock).collect()
    })
}

async fn sequential(client: &Client) -> Value {
    json!([count_stocks(client).await, count_stocks(client).await])
}

async fn reads(client: &Client, op: &str, args: &Value) -> Value {
    match op {
        "stocks" => stocks(client, args).await,
        "list" => list(client, args).await,
        "prices" => prices(client, args).await,
        "candles" => candles(client, args).await,
        other => panic!("unknown golden op {other}"),
    }
}

async fn run(client: &Client, op: &str, args: &Value) -> Value {
    match op {
        "seq" => sequential(client).await,
        "concurrent" => concurrent(client).await,
        "kr" | "us" => calendars(client, op, args).await,
        _ => reads(client, op, args).await,
    }
}
