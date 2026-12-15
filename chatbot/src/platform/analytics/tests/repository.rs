use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::types::Value;
use time::Month;

use super::{
    DAY_MS, GENERATION, HOUR_MS, LUNA, SOL, TERRA, day, insert_raw, observation, persist, reported,
    scalar, unprice,
};
use crate::platform::analytics::observation::{Billing, Provider, Usage};
use crate::platform::analytics::pricing::TokenPrice;
use crate::platform::analytics::repository::{MillisRange, Repository};
use crate::platform::analytics::snapshot::{Aggregate, Window};
use crate::platform::sqlite::from_unix_ms;
use crate::tests::support::{TempState, text};

async fn open() -> (TempState, Repository) {
    let state = TempState::open().await;
    let repo = Repository::new(Arc::clone(&state.db));
    (state, repo)
}

fn assert_counts_agree(aggregate: &Aggregate) {
    let series: i64 = aggregate
        .series
        .iter()
        .map(|point| point.metrics.count)
        .sum();
    let groups: i64 = aggregate
        .groups
        .iter()
        .map(|group| group.metrics.count)
        .sum();
    assert_eq!(
        (series, groups),
        (aggregate.calls.count, aggregate.calls.count)
    );
}

async fn seed_openai_history(state: &TempState, repo: &Repository, started_ms: i64) {
    let full = Usage {
        cache_write: 300,
        reasoning_output: 70,
        ..reported(1000, 200, 100)
    };
    for (model, operation, usage, search, historical) in [
        (LUNA, GENERATION, full, 0, true),
        (LUNA, GENERATION, reported(272_001, 200, 100), 2, true),
        (SOL, GENERATION, reported(1000, 200, 100), 0, false),
        (SOL, GENERATION, reported(272_001, 200, 100), 1, true),
        (LUNA, GENERATION, Usage::default(), 0, true),
        (LUNA, "image_generation", reported(1000, 0, 0), 0, true),
        (
            LUNA,
            GENERATION,
            Usage {
                cache_write: 1001,
                ..reported(1000, 0, 0)
            },
            0,
            true,
        ),
        (
            LUNA,
            GENERATION,
            reported(i64::MAX / 200 + 1, 0, 0),
            0,
            true,
        ),
    ] {
        let mut observation = observation(Provider::OpenAi, model, "", started_ms);
        observation.operation = operation.to_owned();
        observation.usage = usage;
        observation.search_requests = search;
        observation.additional_cost_unknown = operation == "image_generation";
        let id = observation.id.clone();
        persist(repo, observation).await;
        if historical {
            unprice(state, &id).await;
        }
    }
    insert_raw(state, "openai_compatible", LUNA, started_ms).await;
}

#[tokio::test]
async fn historical_openai_rows_are_priced_at_read_time() {
    let (state, repo) = open().await;
    let now = day(2026, Month::September, 30) + 12 * HOUR_MS;
    seed_openai_history(&state, &repo, now - HOUR_MS).await;
    let snapshot = repo
        .read_at(Window::Day, from_unix_ms(now))
        .await
        .expect("read");
    let calls = &snapshot.aggregate.calls;
    assert_eq!(
        (calls.count, calls.cost_complete, calls.search_requests),
        (9, 2, 3)
    );
    assert_eq!(calls.estimated_cost_usd.as_deref(), Some("1.1459427"));
    assert_eq!(snapshot.aggregate.series.len(), 1);
    assert_eq!(
        snapshot.aggregate.series[0].metrics.estimated_cost_usd,
        calls.estimated_cost_usd
    );
    let unpriced: i64 = scalar(&state.db, "SELECT count(*) FROM admin_ai_observations WHERE estimated_cost_nanousd IS NULL AND price_version = 'unpriced'", Vec::new()).await;
    assert_eq!(unpriced, 8);
    state.close().await;
}

async fn seed_receipts(state: &TempState, repo: &Repository, now: i64) -> (String, String) {
    let usage = Usage {
        cache_write: 300,
        ..reported(1000, 200, 100)
    };
    let mut terra = observation(Provider::OpenAi, TERRA, "", now - 15 * DAY_MS);
    terra.usage = usage;
    let terra_id = terra.id.clone();
    persist(repo, terra).await;
    unprice(state, &terra_id).await;
    let mut sol = observation(Provider::OpenAi, SOL, "", now - HOUR_MS);
    sol.usage = usage;
    sol.search_requests = 4;
    sol.billing = Billing {
        service_tier: "priority".to_owned(),
        billable_search_requests: Some(2),
        image: None,
    };
    let sol_id = sol.id.clone();
    persist(repo, sol).await;
    (terra_id, sol_id)
}

#[tokio::test]
async fn billing_receipts_persist_and_historical_terra_is_recalculated() {
    let (state, repo) = open().await;
    let now = day(2026, Month::September, 30) + 12 * HOUR_MS;
    let (terra_id, sol_id) = seed_receipts(&state, &repo, now).await;
    let stored: String = scalar(
        &state.db,
        "SELECT billing || '|' || estimated_cost_nanousd FROM admin_ai_observations WHERE id = ?1",
        vec![text(&sol_id)],
    )
    .await;
    assert_eq!(
        stored,
        r#"{"service_tier":"priority","billable_search_requests":2}|25540000"#
    );
    let snapshot = repo
        .read_at(Window::Month, from_unix_ms(now))
        .await
        .expect("read");
    let calls = &snapshot.aggregate.calls;
    assert_eq!(calls.cost_complete, 2);
    assert_eq!(
        calls
            .estimated_cost_usd
            .as_deref()
            .map(|usd| usd.trim_end_matches('0')),
        Some("0.02853")
    );
    let unchanged: bool = scalar(
        &state.db,
        "SELECT estimated_cost_nanousd IS NULL FROM admin_ai_observations WHERE id = ?1",
        vec![text(&terra_id)],
    )
    .await;
    assert!(unchanged);
    state.close().await;
}

const PRICE_FIRST_MS: i64 = day(2026, Month::September, 1);
const PRICE_NEXT_MS: i64 = PRICE_FIRST_MS + DAY_MS;
const HISTORICAL_PRICES: &[TokenPrice] = &[
    historical_price(LUNA, PRICE_NEXT_MS, 20, "new"),
    historical_price(SOL, PRICE_FIRST_MS, 30, "other"),
    historical_price(LUNA, PRICE_FIRST_MS, 10, "old"),
];

const fn historical_price(
    model: &'static str,
    since_ms: i64,
    input: i64,
    version: &'static str,
) -> TokenPrice {
    TokenPrice {
        model,
        since_ms,
        input,
        cached_input: 0,
        cache_write: 0,
        output: 0,
        long_context_above: i64::MAX,
        version,
    }
}

type WindowRow = (SystemTime, &'static str, i64, i64, bool);

fn price_window_rows() -> [WindowRow; 8] {
    let micro = Duration::from_micros(1);
    let (first, next) = (from_unix_ms(PRICE_FIRST_MS), from_unix_ms(PRICE_NEXT_MS));
    let tokens = 1_000_000;
    [
        (first - micro, LUNA, tokens, 0, false),
        (first, LUNA, tokens, 0, false),
        (next - micro, LUNA, tokens, 0, false),
        (next, LUNA, tokens, 0, false),
        (next + Duration::from_hours(1), LUNA, tokens, 1, false),
        (next, SOL, tokens, 0, false),
        (next, LUNA, tokens, 0, true),
        (next, LUNA, i64::MAX / 20 + 1, 0, false),
    ]
}

async fn seed_price_windows(state: &TempState, repo: &Repository) {
    for (started_at, model, input, search, saved) in price_window_rows() {
        let mut observation = observation(Provider::OpenAi, model, "", 0);
        observation.started_at = started_at;
        observation.usage = reported(input, 0, 0);
        observation.search_requests = search;
        let id = observation.id.clone();
        persist(repo, observation).await;
        let (cost, version) = if saved {
            (Value::Integer(123), "saved-version")
        } else {
            (Value::Null, "unpriced")
        };
        let args = vec![
            text(&id),
            cost,
            Value::Integer(i64::from(saved)),
            text(version),
        ];
        state.exec("UPDATE admin_ai_observations SET estimated_cost_nanousd=?2, cost_complete=?3, price_version=?4 WHERE id=?1", args).await.expect("set stored price");
    }
}

#[tokio::test]
async fn price_windows_do_not_duplicate_observations() {
    let (state, repo) = open().await;
    seed_price_windows(&state, &repo).await;
    let range = MillisRange {
        from: PRICE_FIRST_MS - HOUR_MS,
        to: PRICE_NEXT_MS + 2 * HOUR_MS,
        stride: HOUR_MS,
    };
    let reading = repo
        .read_range(range, HISTORICAL_PRICES)
        .await
        .expect("read");
    let calls = &reading.aggregate.calls;
    assert_eq!((calls.count, calls.cost_complete), (8, 5));
    assert_eq!(
        calls
            .estimated_cost_usd
            .as_deref()
            .map(|usd| usd.trim_end_matches('0')),
        Some("0.090000123")
    );
    assert_counts_agree(&reading.aggregate);
    let stored: String = scalar(&state.db, "SELECT count(*) FILTER (WHERE price_version='unpriced' AND estimated_cost_nanousd IS NULL) || '/' || count(*) FILTER (WHERE price_version='saved-version' AND estimated_cost_nanousd=123) FROM admin_ai_observations", Vec::new()).await;
    assert_eq!(stored, "7/1");
    state.close().await;
}
