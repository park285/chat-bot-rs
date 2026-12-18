pub(super) mod numeric;

use std::collections::{BTreeMap, HashMap};

use thiserror::Error;

use super::pricing::TokenPrice;
use super::snapshot::{Aggregate, Group, Metrics, Millis, Point};

const GROUP_ROW_LIMIT: usize = 65;
const REQUEST_OPERATION: &str = "request";
const UNPRICED: &str = "unpriced";
const OPENAI: &str = "openai";
const MAX_COST_HALVES: u128 = 18_446_744_073_709_551_614;
const PERCENTILE: f64 = 0.95;
const TWO_POW_32: f64 = 4_294_967_296.0;
const DATE_BIN_ORIGIN_MS: i64 = 946_684_800_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AggregateError {
    #[error("analytics total exceeds int64")]
    Range,
    #[error("format analytics average")]
    Average,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub provider: String,
    pub model: String,
    pub operation: String,
    pub started_at: i64,
    pub duration_ms: u32,
    pub outcome: String,
    pub reported: bool,
    pub input: i64,
    pub output: i64,
    pub cached_input: i64,
    pub cache_write: i64,
    pub reasoning: i64,
    pub cost: Option<u64>,
    pub complete: bool,
    pub price_version: String,
    pub search: i64,
}

#[derive(Clone, Copy)]
struct PriceWindow {
    price: TokenPrice,
    until_ms: Option<i64>,
}

impl PriceWindow {
    fn covers(&self, at: i64) -> bool {
        at >= self.price.since_ms && self.until_ms.is_none_or(|until| at < until)
    }
}

#[derive(Clone, Copy)]
struct RowCost {
    halves: Option<u128>,
    complete: bool,
}

type GroupKey = (String, String, String);

#[derive(Default)]
struct Track {
    summary: Option<Accumulator>,
    series: BTreeMap<i64, Accumulator>,
}

pub struct Aggregation {
    windows: HashMap<&'static str, Vec<PriceWindow>>,
    stride_ms: i64,
    calls: Track,
    requests: Track,
    groups: BTreeMap<GroupKey, Accumulator>,
}

impl Aggregation {
    pub fn new(prices: &[TokenPrice], stride_ms: i64) -> Self {
        Self {
            windows: price_windows(prices),
            stride_ms,
            calls: Track::default(),
            requests: Track::default(),
            groups: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, row: &Row) {
        let cost = self.row_cost(row);
        let bucket = row
            .started_at
            .wrapping_sub(DATE_BIN_ORIGIN_MS)
            .div_euclid(self.stride_ms);
        let bucket = DATE_BIN_ORIGIN_MS.wrapping_add(bucket.wrapping_mul(self.stride_ms));
        let requested = row.operation == REQUEST_OPERATION;
        let track = if requested {
            &mut self.requests
        } else {
            &mut self.calls
        };
        track.summary.get_or_insert_default().add(row, cost);
        track.series.entry(bucket).or_default().add(row, cost);
        if !requested {
            let key = (
                row.provider.clone(),
                row.model.clone(),
                row.operation.clone(),
            );
            self.groups.entry(key).or_default().add(row, cost);
        }
    }

    pub fn finish(self) -> Result<Aggregate, AggregateError> {
        let groups = self
            .groups
            .into_iter()
            .take(GROUP_ROW_LIMIT)
            .map(|((provider, model, operation), accumulator)| {
                Ok(Group {
                    provider,
                    model,
                    operation,
                    metrics: accumulator.metrics()?,
                })
            })
            .collect::<Result<_, AggregateError>>()?;
        Ok(Aggregate {
            calls: summary(self.calls.summary)?,
            requests: summary(self.requests.summary)?,
            series: points(self.calls.series)?,
            request_series: points(self.requests.series)?,
            groups,
        })
    }

    fn row_cost(&self, row: &Row) -> RowCost {
        if let Some(cost) = row.cost {
            return RowCost {
                halves: Some(u128::from(cost) * 2),
                complete: row.complete,
            };
        }
        match self.estimate(row) {
            Some(halves) if halves <= MAX_COST_HALVES => RowCost {
                halves: Some(halves),
                complete: row.complete || row.search == 0,
            },
            _ => RowCost {
                halves: None,
                complete: row.complete,
            },
        }
    }

    fn estimate(&self, row: &Row) -> Option<u128> {
        if !matches!(
            row.operation.as_str(),
            "generation" | "grounding" | "context_memory"
        ) || row.provider != OPENAI
            || row.price_version != UNPRICED
            || !row.reported
            || row.cache_write > row.input - row.cached_input
        {
            return None;
        }
        let window = self
            .windows
            .get(row.model.as_str())?
            .iter()
            .find(|window| window.covers(row.started_at))?;
        let price = window.price;
        let (input_factor, output_factor) = if row.input > price.long_context_above {
            (4, 3)
        } else {
            (2, 2)
        };
        let uncached = row.input - row.cached_input - row.cache_write;
        let input = product(uncached, price.input)
            .checked_add(product(row.cached_input, price.cached_input))?
            .checked_add(product(row.cache_write, price.cache_write))?
            .checked_mul(input_factor)?;
        let output = product(row.output, price.output).checked_mul(output_factor)?;
        u128::try_from(input.checked_add(output)?).ok()
    }
}

fn product(quantity: i64, rate: i64) -> i128 {
    i128::from(quantity) * i128::from(rate)
}

fn price_windows(prices: &[TokenPrice]) -> HashMap<&'static str, Vec<PriceWindow>> {
    let mut sorted = prices.to_vec();
    sorted.sort_by(|a, b| a.model.cmp(b.model).then(a.since_ms.cmp(&b.since_ms)));
    let mut windows: HashMap<&'static str, Vec<PriceWindow>> = HashMap::new();
    for (index, price) in sorted.iter().enumerate() {
        let until_ms = sorted
            .get(index + 1)
            .filter(|next| next.model == price.model)
            .map(|next| next.since_ms);
        windows.entry(price.model).or_default().push(PriceWindow {
            price: *price,
            until_ms,
        });
    }
    windows
}

fn summary(accumulator: Option<Accumulator>) -> Result<Metrics, AggregateError> {
    accumulator.map_or_else(|| Ok(Metrics::default()), Accumulator::metrics)
}

fn points(series: BTreeMap<i64, Accumulator>) -> Result<Vec<Point>, AggregateError> {
    series
        .into_iter()
        .map(|(at, accumulator)| {
            Ok(Point {
                at,
                metrics: accumulator.metrics()?,
            })
        })
        .collect()
}

#[derive(Default)]
struct Accumulator {
    count: i64,
    succeeded: i64,
    failed: i64,
    canceled: i64,
    unknown: i64,
    duration_sum: i64,
    durations: Vec<u32>,
    input: i64,
    output: i64,
    cached_input: i64,
    cache_write: i64,
    reasoning: i64,
    usage_reported: i64,
    cost_halves: Option<u128>,
    cost_complete: i64,
    search: i64,
    overflow: bool,
}

impl Accumulator {
    fn add(&mut self, row: &Row, cost: RowCost) {
        self.count += 1;
        match row.outcome.as_str() {
            "succeeded" => self.succeeded += 1,
            "failed" => self.failed += 1,
            "canceled" => self.canceled += 1,
            "unknown" => self.unknown += 1,
            _ => {}
        }
        self.duration_sum = self.sum(self.duration_sum, i64::from(row.duration_ms));
        self.durations.push(row.duration_ms);
        self.search = self.sum(self.search, row.search);
        if row.reported {
            self.usage_reported += 1;
            self.input = self.sum(self.input, row.input);
            self.output = self.sum(self.output, row.output);
            self.cached_input = self.sum(self.cached_input, row.cached_input);
            self.cache_write = self.sum(self.cache_write, row.cache_write);
            self.reasoning = self.sum(self.reasoning, row.reasoning);
        }
        if let Some(halves) = cost.halves {
            self.cost_halves = Some(self.cost_halves.unwrap_or_default() + halves);
        }
        if cost.complete {
            self.cost_complete += 1;
        }
    }

    const fn sum(&mut self, total: i64, value: i64) -> i64 {
        if value > i64::MAX.wrapping_sub(total) {
            self.overflow = true;
            return total;
        }
        total.wrapping_add(value)
    }

    fn metrics(mut self) -> Result<Metrics, AggregateError> {
        if self.overflow {
            return Err(AggregateError::Range);
        }
        let average = numeric::average(self.duration_sum, self.count)?;
        self.durations.sort_unstable();
        let p95 = percentile(&self.durations).ok_or(AggregateError::Range)?;
        let estimated_cost_usd = self
            .cost_halves
            .map(|halves| numeric::usd(halves).ok_or(AggregateError::Range))
            .transpose()?;
        Ok(Metrics {
            count: self.count,
            succeeded: self.succeeded,
            failed: self.failed,
            canceled: self.canceled,
            unknown: self.unknown,
            average_ms: Some(Millis(average)),
            p95_ms: Some(Millis(p95)),
            input_tokens: self.input,
            output_tokens: self.output,
            cached_input_tokens: self.cached_input,
            cache_write_tokens: self.cache_write,
            reasoning_output_tokens: self.reasoning,
            usage_reported: self.usage_reported,
            estimated_cost_usd,
            cost_complete: self.cost_complete,
            search_requests: self.search,
        })
    }
}

fn percentile(sorted: &[u32]) -> Option<f64> {
    let position = PERCENTILE * exact_f64(sorted.len().checked_sub(1)?);
    let first = position.floor();
    let first_index = usize::try_from(chatbot_platform::numeric::saturating_i64(first)).ok()?;
    let second_index =
        usize::try_from(chatbot_platform::numeric::saturating_i64(position.ceil())).ok()?;
    let low = f64::from(*sorted.get(first_index)?);
    if first_index == second_index {
        return Some(low);
    }
    let spread = f64::from(*sorted.get(second_index)?) - low;
    let offset = (position - first) * spread;
    Some(low + offset)
}

fn exact_f64(value: usize) -> f64 {
    let wide = value as u64;
    let [high, low] = [wide >> 32, wide & 0xffff_ffff]
        .map(|half| f64::from(u32::try_from(half).unwrap_or_default()));
    high.mul_add(TWO_POW_32, low)
}
