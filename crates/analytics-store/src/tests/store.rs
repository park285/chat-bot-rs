mod coverage;
mod fixture;
mod repository;
mod writer;

use std::sync::Arc;

use crate::{Repository, utc_midnight_ms};
use chatbot_observability::analytics::{Observation, Outcome, Provider, Usage};
use chatbot_state::storage::statedb::{StateDb, from_unix_ms};
use chatbot_state::testsupport::{TempState, text};
use sqlitedb::rusqlite::types::{FromSql, Value};
use time::Month;
use tokio::time::Instant;

const LUNA: &str = "gpt-6-luna";
const TERRA: &str = "gpt-5.6-terra";
const SOL: &str = "gpt-6.1-sol";
const GENERATION: &str = "generation";
const GLOBAL: &str = "global";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

const INSERT_ROW_SQL: &str = "INSERT INTO admin_ai_observations (
    id, provider, model, operation, started_at, duration_ms, outcome, usage_reported,
    input_tokens, output_tokens, cached_input_tokens, cache_write_tokens, reasoning_output_tokens,
    estimated_cost_nanousd, cost_complete, price_version, search_requests
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)";

const UNPRICE_SQL: &str = "UPDATE admin_ai_observations SET estimated_cost_nanousd = NULL, cost_complete = 0, price_version = 'unpriced' WHERE id = ?1";

const fn day(year: i32, month: Month, day: u8) -> i64 {
    utc_midnight_ms(year, month, day)
}

fn observation(provider: Provider, model: &str, region: &str, started_ms: i64) -> Observation {
    let mut observation = Observation::start(provider, model, region, GENERATION);
    observation.started_at = from_unix_ms(started_ms);
    observation.outcome = Some(Outcome::Succeeded);
    observation
}

const fn reported(input: i64, cached_input: i64, output: i64) -> Usage {
    Usage {
        reported: true,
        input,
        output,
        cached_input,
        cache_write: 0,
        reasoning_output: 0,
    }
}

fn deadline() -> Instant {
    Instant::now() + std::time::Duration::from_secs(5)
}

async fn persist(repo: &Repository, observation: Observation) {
    let errors = repo.recording_errors();
    repo.persist_batch(vec![observation], deadline()).await;
    assert_eq!(repo.recording_errors(), errors, "persist observation");
}

async fn unprice(state: &TempState, id: &str) {
    state
        .exec(UNPRICE_SQL, vec![text(id)])
        .await
        .expect("mark historical row");
}

async fn scalar<T: FromSql + Send + 'static>(
    db: &Arc<StateDb>,
    sql: &'static str,
    args: Vec<Value>,
) -> T {
    db.read(move |connection| {
        connection
            .query_row(sql, sqlitedb::rusqlite::params_from_iter(args), |row| {
                row.get(0)
            })
            .map_err(|source| sqlitedb::Error::Sqlite {
                action: "test query",
                source,
            })
    })
    .await
    .expect("test query")
}

async fn insert_raw(state: &TempState, provider: &str, model: &str, started_ms: i64) {
    let id = Observation::start(Provider::Chatbot, "m", "", "request").id;
    let mut args = vec![text(&id), text(provider), text(model), text(GENERATION)];
    args.extend([started_ms, 1].map(Value::Integer));
    args.push(text("succeeded"));
    args.extend([1, 1000, 0, 0, 0, 0].map(Value::Integer));
    args.extend([
        Value::Null,
        Value::Integer(0),
        text("unpriced"),
        Value::Integer(0),
    ]);
    state
        .exec(INSERT_ROW_SQL, args)
        .await
        .expect("insert raw row");
}
