mod cost;
mod json;
mod pricing;
mod store;
mod validity;

use chatbot_observability::analytics::{Observation, Outcome, Provider, Usage};
use chatbot_platform::sqlite::from_unix_ms;
use time::Month;

use super::pricing::utc_midnight_ms;

const LUNA: &str = "gpt-6-luna";
const TERRA: &str = "gpt-5.6-terra";
const SOL: &str = "gpt-6.1-sol";
const ARGON: &str = "gemini-4-argon";
const GENERATION: &str = "generation";
const GLOBAL: &str = "global";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

type Mutation = fn(&mut Observation);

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
