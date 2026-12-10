use std::sync::Arc;

use serde_json::{Number, Value as Json, json};
use sqlitedb::rusqlite::types::Value;
use time::Month;

use super::{DAY_MS, GENERATION, HOUR_MS, INSERT_ROW_SQL, LUNA, MINUTE_MS, SOL, day};
use crate::platform::analytics::pricing::TokenPrice;
use crate::platform::analytics::repository::{MillisRange, Reading, Repository};
use crate::tests::support::{TempState, text};

const FIXTURE: &str = include_str!("../testdata/read_postgres_fixture.json");
const BASE: i64 = day(2026, Month::October, 1);
const OUTCOMES: [&str; 7] = [
    "succeeded",
    "succeeded",
    "failed",
    "succeeded",
    "canceled",
    "succeeded",
    "unknown",
];
const PRICES: &[TokenPrice] = &[
    fixture_price(LUNA, BASE - 10 * DAY_MS, [100, 10, 125, 501], "luna-v1"),
    fixture_price(LUNA, BASE + 12 * HOUR_MS, [300, 30, 375, 1501], "luna-v2"),
    fixture_price(SOL, BASE - DAY_MS, [2000, 100, 2500, 10_001], "sol-v1"),
];

const fn fixture_price(
    model: &'static str,
    since_ms: i64,
    [input, cached_input, cache_write, output]: [i64; 4],
    version: &'static str,
) -> TokenPrice {
    TokenPrice {
        model,
        since_ms,
        input,
        cached_input,
        cache_write,
        output,
        long_context_above: 272_000,
        version,
    }
}

#[derive(Clone, Default)]
struct Row {
    provider: &'static str,
    model: String,
    operation: &'static str,
    started_at: i64,
    duration_ms: i64,
    outcome: &'static str,
    reported: bool,
    tokens: [i64; 5],
    cost: Option<i64>,
    price_version: &'static str,
    search: i64,
}

impl Row {
    fn args(self, index: usize) -> Vec<Value> {
        let [input, output, cached, write, reasoning] = self.tokens;
        let mut args = vec![
            text(&format!("00000000-0000-4000-8000-{index:012}")),
            text(self.provider),
            text(&self.model),
            text(self.operation),
        ];
        args.extend([self.started_at, self.duration_ms].map(Value::Integer));
        args.push(text(if self.outcome.is_empty() {
            "succeeded"
        } else {
            self.outcome
        }));
        args.extend(
            [
                i64::from(self.reported),
                input,
                output,
                cached,
                write,
                reasoning,
            ]
            .map(Value::Integer),
        );
        args.push(self.cost.map_or(Value::Null, Value::Integer));
        args.push(Value::Integer(i64::from(self.cost.is_some())));
        args.push(text(if self.price_version.is_empty() {
            "unpriced"
        } else {
            self.price_version
        }));
        args.push(Value::Integer(self.search));
        args
    }
}

fn vertex_rows() -> Vec<Row> {
    (0..25_usize)
        .zip(0_i64..)
        .map(|(index, i)| {
            let reported = i % 5 != 0;
            Row {
                provider: "vertex",
                model: "gemini-3.8-flash".to_owned(),
                operation: GENERATION,
                started_at: BASE + i * 7 * MINUTE_MS + 13_000,
                duration_ms: (i * 37) % 101 + 1,
                outcome: OUTCOMES[index % OUTCOMES.len()],
                reported,
                tokens: if reported {
                    [1000 + i * 17, 100 + i, i * 3, 0, i]
                } else {
                    [0; 5]
                },
                cost: (i % 3 == 0).then_some(i * 1000 + 7),
                price_version: "vertex-standard",
                ..Row::default()
            }
        })
        .collect()
}

fn openai(
    model: &str,
    operation: &'static str,
    started_at: i64,
    [input, cached, write, output, search]: [i64; 5],
) -> Row {
    Row {
        provider: "openai",
        model: model.to_owned(),
        operation,
        started_at,
        duration_ms: 250,
        reported: true,
        tokens: [input, output, cached, write, 0],
        search,
        ..Row::default()
    }
}

type OpenAiRow = (&'static str, &'static str, i64, [i64; 5]);

const OPENAI_ROWS: [OpenAiRow; 10] = [
    (LUNA, GENERATION, HOUR_MS, [1000, 200, 300, 100, 0]),
    (LUNA, GENERATION, 12 * HOUR_MS - 1, [1000, 200, 300, 100, 0]),
    (LUNA, GENERATION, 12 * HOUR_MS, [1000, 200, 300, 100, 0]),
    (LUNA, "grounding", 2 * HOUR_MS, [272_001, 0, 0, 1, 0]),
    (LUNA, "context_memory", 3 * HOUR_MS, [272_003, 1, 0, 3, 2]),
    (SOL, GENERATION, 4 * HOUR_MS, [272_001, 200, 0, 1, 0]),
    (SOL, GENERATION, 5 * HOUR_MS, [1000, 200, 801, 100, 0]),
    (LUNA, "image_generation", 6 * HOUR_MS, [1000, 0, 0, 0, 0]),
    (
        LUNA,
        GENERATION,
        7 * HOUR_MS,
        [i64::MAX / 100 + 1, 0, 0, 0, 0],
    ),
    ("gpt-unknown", GENERATION, 8 * HOUR_MS, [1000, 0, 0, 10, 0]),
];

fn openai_rows() -> Vec<Row> {
    let mut rows: Vec<Row> = OPENAI_ROWS
        .iter()
        .map(|&(model, operation, offset, tokens)| openai(model, operation, BASE + offset, tokens))
        .collect();
    rows.push(Row {
        reported: false,
        ..openai(LUNA, GENERATION, BASE + 9 * HOUR_MS, [0; 5])
    });
    rows.push(Row {
        price_version: "saved",
        ..openai(LUNA, GENERATION, BASE + 10 * HOUR_MS, [1000, 0, 0, 10, 0])
    });
    let saved_at = BASE + 10 * HOUR_MS + MINUTE_MS;
    rows.push(Row {
        cost: Some(123),
        price_version: "saved",
        ..openai(SOL, GENERATION, saved_at, [1000, 0, 0, 10, 0])
    });
    rows
}

fn request_rows() -> Vec<Row> {
    (0..7_usize)
        .zip(0_i64..)
        .map(|(index, i)| Row {
            provider: "chatbot",
            model: "webhook".to_owned(),
            operation: "request",
            started_at: BASE + i * 3 * HOUR_MS + 59_000,
            duration_ms: 1000 + i * 333,
            outcome: OUTCOMES[(index + 2) % OUTCOMES.len()],
            ..Row::default()
        })
        .collect()
}

fn saved_rows() -> Vec<Row> {
    let anthropic = ["Zeta-1", "alpha", "beta.1", "beta-2", "beta_3", "B"]
        .into_iter()
        .zip(0_i64..)
        .map(|(model, i)| Row {
            provider: "anthropic",
            model: model.to_owned(),
            operation: GENERATION,
            started_at: BASE + 20 * HOUR_MS + i * MINUTE_MS,
            duration_ms: 10 * i,
            reported: true,
            tokens: [10, 1, 0, 0, 0],
            cost: Some(i),
            price_version: "saved",
            ..Row::default()
        });
    let gemini = [
        12_345_678_901_234,
        1_000_000_000,
        999_999_999,
        10_000_000_000,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, amount)| Row {
        provider: "gemini_api",
        model: format!("cost-{i}"),
        operation: GENERATION,
        started_at: BASE + 21 * HOUR_MS,
        duration_ms: 5,
        reported: true,
        tokens: [1, 0, 0, 0, 0],
        cost: Some(amount),
        price_version: "saved",
        ..Row::default()
    });
    anthropic.chain(gemini).collect()
}

fn edge_rows() -> Vec<Row> {
    let average = [1, 2, 2, 2, 2, 2, 3, 3]
        .into_iter()
        .zip(0_i64..)
        .map(|(duration_ms, i)| Row {
            provider: "anthropic_compatible",
            model: "avg-half".to_owned(),
            operation: GENERATION,
            started_at: BASE + 22 * HOUR_MS + i * MINUTE_MS,
            duration_ms,
            price_version: "anthropic-standard",
            ..Row::default()
        });
    let outside = [BASE - 1, BASE + DAY_MS, BASE - 40 * DAY_MS].map(|started_at| Row {
        provider: "vertex",
        model: "outside".to_owned(),
        operation: GENERATION,
        started_at,
        duration_ms: 7,
        ..Row::default()
    });
    average.chain(outside).collect()
}

fn normalized(value: Json) -> Json {
    match value {
        Json::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() && float.fract() == 0.0 => Json::Number(Number::from(
                crate::platform::numeric::saturating_i64(float),
            )),
            _ => Json::Number(number),
        },
        Json::Array(items) => Json::Array(items.into_iter().map(normalized).collect()),
        Json::Object(members) => Json::Object(
            members
                .into_iter()
                .map(|(key, member)| (key, normalized(member)))
                .collect(),
        ),
        other => other,
    }
}

fn reading_json(reading: &Reading) -> Json {
    let aggregate = &reading.aggregate;
    json!({
        "calls": aggregate.calls,
        "requests": aggregate.requests,
        "series": aggregate.series,
        "requestSeries": aggregate.request_series,
        "groups": aggregate.groups,
        "availableSince": reading.available_since,
    })
}

#[tokio::test]
async fn read_matches_the_postgres_fixture() {
    let state = TempState::open().await;
    let rows = [
        vertex_rows(),
        openai_rows(),
        request_rows(),
        saved_rows(),
        edge_rows(),
    ]
    .concat();
    for (index, row) in rows.into_iter().enumerate() {
        state
            .exec(INSERT_ROW_SQL, row.args(index))
            .await
            .expect("insert fixture row");
    }
    let fixtures: serde_json::Map<String, Json> =
        serde_json::from_str(FIXTURE).expect("fixture json");
    assert_eq!(fixtures.len(), 4);
    let repo = Repository::new(Arc::clone(&state.db));
    for (name, from, to, stride) in [
        ("day_5m", BASE, BASE + DAY_MS, 5 * MINUTE_MS),
        ("day_6h", BASE, BASE + DAY_MS, 6 * HOUR_MS),
        (
            "empty",
            BASE + 30 * DAY_MS,
            BASE + 31 * DAY_MS,
            5 * MINUTE_MS,
        ),
        (
            "luna_boundary",
            BASE + 11 * HOUR_MS,
            BASE + 13 * HOUR_MS,
            HOUR_MS,
        ),
    ] {
        let reading = repo
            .read_range(MillisRange { from, to, stride }, PRICES)
            .await
            .expect("read fixture");
        let encoded = serde_json::to_string(&reading_json(&reading)).expect("encode reading");
        let decoded = serde_json::from_str(&encoded).expect("decode reading");
        assert_eq!(
            normalized(decoded),
            normalized(fixtures[name].clone()),
            "{name}"
        );
    }
    state.close().await;
}
