mod image;

use std::time::SystemTime;

use time::{Date, Month};

use super::observation::{Observation, Provider};
use chatbot_platform::sqlite::from_unix_ms;

const UNPRICED: &str = "unpriced";
const UNPRICED_TIER: &str = "unpriced-tier";
const OVERFLOW: &str = "overflow";
const SEARCH_NANODOLLARS: i64 = 10_000_000;
const VERTEX_FLASH_MODEL: &str = "gemini-3.8-flash";
const VERTEX_FLASH_SINCE_MS: i64 = utc_midnight_ms(2026, Month::September, 13);
const VERTEX_FLASH_REPRICED_MS: i64 = utc_midnight_ms(2027, Month::January, 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenPrice {
    pub model: &'static str,
    pub since_ms: i64,
    pub input: i64,
    pub cached_input: i64,
    pub cache_write: i64,
    pub output: i64,
    pub long_context_above: i64,
    pub version: &'static str,
}

impl TokenPrice {
    fn applies(&self, model: &str, started_at: SystemTime) -> bool {
        self.model == model && started_at >= from_unix_ms(self.since_ms)
    }
}

pub const OPENAI_PRICES: &[TokenPrice] = &[
    TokenPrice {
        model: "gpt-5.6-terra",
        since_ms: utc_midnight_ms(2026, Month::July, 30),
        input: 2000,
        cached_input: 200,
        cache_write: 2500,
        output: 12_000,
        long_context_above: 272_000,
        version: "openai-standard-2026-07-30",
    },
    TokenPrice {
        model: "gpt-6-luna",
        since_ms: utc_midnight_ms(2026, Month::September, 22),
        input: 100,
        cached_input: 10,
        cache_write: 125,
        output: 500,
        long_context_above: 272_000,
        version: "openai-standard-2026-09-22",
    },
    TokenPrice {
        model: "gpt-6.1-sol",
        since_ms: utc_midnight_ms(2026, Month::September, 30),
        input: 2000,
        cached_input: 100,
        cache_write: 2500,
        output: 10_000,
        long_context_above: 272_000,
        version: "openai-standard-2026-09-30",
    },
];

const GEMINI_STANDARD_PRICES: &[TokenPrice] = &[
    gemini_price(
        "gemini-4-argon",
        utc_midnight_ms(2026, Month::October, 20),
        [2000, 100, 10_000],
        "gemini-standard-2026-10-20",
    ),
    gemini_price(
        "gemini-4-argon",
        utc_midnight_ms(2026, Month::December, 1),
        [4000, 200, 20_000],
        "gemini-standard-2026-12-01",
    ),
    gemini_price(
        "gemini-4-neon",
        utc_midnight_ms(2026, Month::November, 18),
        [3000, 150, 15_000],
        "gemini-standard-2026-11-18",
    ),
];

const GEMINI_API_CARBON_PRICES: &[TokenPrice] = &[
    gemini_price(
        "gemini-4-carbon",
        utc_midnight_ms(2026, Month::November, 10),
        [2000, 100, 10_000],
        "gemini-standard-2026-11-10",
    ),
    gemini_price(
        "gemini-4-carbon",
        utc_midnight_ms(2026, Month::December, 1),
        [4000, 200, 20_000],
        "gemini-standard-2026-12-01",
    ),
];

pub const fn utc_midnight_ms(year: i32, month: Month, day: u8) -> i64 {
    match Date::from_calendar_date(year, month, day) {
        Ok(date) => date.midnight().assume_utc().unix_timestamp() * 1000,
        Err(_) => panic!("price table date is not a calendar date"),
    }
}

const fn gemini_price(
    model: &'static str,
    since_ms: i64,
    [input, cached_input, output]: [i64; 3],
    version: &'static str,
) -> TokenPrice {
    TokenPrice {
        model,
        since_ms,
        input,
        cached_input,
        cache_write: 0,
        output,
        long_context_above: 0,
        version,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub nanodollars: Option<i64>,
    pub complete: bool,
    pub version: String,
}

impl Estimate {
    fn unpriced(version: impl Into<String>) -> Self {
        Self {
            nanodollars: None,
            complete: false,
            version: version.into(),
        }
    }
}

struct Rates {
    input: i64,
    cached: i64,
    write: i64,
    output: i64,
    version: String,
}

impl Rates {
    fn unpriced(version: &str) -> Self {
        Self {
            input: 0,
            cached: 0,
            write: 0,
            output: 0,
            version: version.to_owned(),
        }
    }

    const fn scaled(
        price: &TokenPrice,
        [numerator, denominator]: [i64; 2],
        version: String,
    ) -> Self {
        Self {
            input: price.input * numerator / denominator,
            cached: price.cached_input * numerator / denominator,
            write: price.cache_write * numerator / denominator,
            output: price.output * numerator / denominator,
            version,
        }
    }
}

impl Observation {
    pub fn estimate(&self) -> Estimate {
        if !self.is_valid() || !self.usage.reported {
            return Estimate::unpriced(UNPRICED);
        }
        if let Some(image) = self.billing.image {
            return image::estimate(self, image);
        }
        let rates = token_rates(self);
        let usage = self.usage;
        if rates.input == 0 {
            return Estimate::unpriced(rates.version);
        }
        let uncached = usage.input - usage.cached_input;
        if (rates.write == 0 && usage.cache_write != 0) || usage.cache_write > uncached {
            return Estimate::unpriced(UNPRICED);
        }
        let Some(cost) = priced_sum(&[
            (uncached - usage.cache_write, rates.input),
            (usage.cached_input, rates.cached),
            (usage.cache_write, rates.write),
            (usage.output, rates.output),
        ]) else {
            return Estimate::unpriced(OVERFLOW);
        };
        if self.provider == Provider::OpenAi {
            return self.openai_billing(cost, rates.version);
        }
        Estimate {
            nanodollars: Some(cost),
            complete: self.search_requests == 0 && !self.additional_cost_unknown,
            version: rates.version,
        }
    }

    fn openai_billing(&self, cost: i64, mut version: String) -> Estimate {
        let tier = self.billing.service_tier.as_str();
        let (multiplier, divisor) = match tier {
            "" | "default" | "standard" => (1, 1),
            "priority" | "fast" => (2, 1),
            "flex" | "batch" => (1, 2),
            _ => return Estimate::unpriced(UNPRICED_TIER),
        };
        if (multiplier, divisor) != (1, 1) {
            version.push('-');
            version.push_str(tier);
        }
        let Some(cost) = cost.checked_mul(multiplier) else {
            return Estimate::unpriced(OVERFLOW);
        };
        let mut cost = cost / divisor + cost % divisor;
        let mut complete = self.search_requests == 0 && !self.additional_cost_unknown;
        if let Some(billable) = self.billing.billable_search_requests {
            let Some(total) = priced_sum(&[(cost, 1), (billable, SEARCH_NANODOLLARS)]) else {
                return Estimate::unpriced(OVERFLOW);
            };
            cost = total;
            complete = !self.additional_cost_unknown;
            version.push_str("-search-v1");
        }
        Estimate {
            nanodollars: Some(cost),
            complete,
            version,
        }
    }
}

fn priced_sum(parts: &[(i64, i64)]) -> Option<i64> {
    parts.iter().try_fold(0_i64, |cost, &(quantity, rate)| {
        quantity
            .checked_mul(rate)
            .and_then(|amount| cost.checked_add(amount))
    })
}

fn token_rates(observation: &Observation) -> Rates {
    if observation.provider == Provider::OpenAi
        && observation.region.is_empty()
        && let Some(price) = latest_price(OPENAI_PRICES, &observation.model, observation.started_at)
    {
        let long_context = observation.usage.input > price.long_context_above;
        let input_factor = if long_context { 2 } else { 1 };
        return Rates {
            input: price.input * input_factor,
            cached: price.cached_input * input_factor,
            write: price.cache_write * input_factor,
            output: if long_context {
                price.output * 3 / 2
            } else {
                price.output
            },
            version: price.version.to_owned(),
        };
    }
    if let Some(price) = gemini4_price(observation) {
        return gemini4_tier_rates(price, &observation.billing.service_tier);
    }
    vertex_flash_rates(observation)
}

fn gemini4_tier_rates(price: &TokenPrice, tier: &str) -> Rates {
    match tier {
        "" | "standard" => Rates::scaled(price, [1, 1], price.version.to_owned()),
        "priority" => Rates::scaled(price, [9, 5], format!("{}-priority", price.version)),
        _ => Rates::unpriced(UNPRICED_TIER),
    }
}

fn gemini4_price(observation: &Observation) -> Option<&'static TokenPrice> {
    let (model, at) = (observation.model.as_str(), observation.started_at);
    match (observation.provider, observation.region.as_str()) {
        (Provider::GeminiApi, "") => latest_price(GEMINI_API_CARBON_PRICES, model, at)
            .or_else(|| latest_price(GEMINI_STANDARD_PRICES, model, at)),
        (Provider::Vertex, "global") => latest_price(GEMINI_STANDARD_PRICES, model, at),
        _ => None,
    }
}

fn vertex_flash_rates(observation: &Observation) -> Rates {
    if observation.provider != Provider::Vertex
        || observation.region != "global"
        || observation.model != VERTEX_FLASH_MODEL
        || observation.started_at < from_unix_ms(VERTEX_FLASH_SINCE_MS)
    {
        return Rates::unpriced(UNPRICED);
    }
    if !matches!(observation.billing.service_tier.as_str(), "" | "standard") {
        return Rates::unpriced(UNPRICED_TIER);
    }
    let (input, cached, output, version) =
        if observation.started_at >= from_unix_ms(VERTEX_FLASH_REPRICED_MS) {
            (1500, 150, 7500, "vertex-global-2027-01-01")
        } else {
            (750, 75, 3750, "vertex-global-2026-09-13")
        };
    Rates {
        input,
        cached,
        write: 0,
        output,
        version: version.to_owned(),
    }
}

pub fn latest_price<'a>(
    prices: &'a [TokenPrice],
    model: &str,
    started_at: SystemTime,
) -> Option<&'a TokenPrice> {
    prices
        .iter()
        .filter(|price| price.applies(model, started_at))
        .fold(None, |latest: Option<&TokenPrice>, price| match latest {
            Some(latest) if price.since_ms <= latest.since_ms => Some(latest),
            _ => Some(price),
        })
}
