use std::time::Duration;

use envutil::duration::format;
use http::StatusCode;

pub(super) const BODY_LIMIT: usize = 1 << 20;

#[cfg(test)]
mod tests;

pub const MAX_SAMPLES: usize = 1 << 20;

#[derive(Debug, Default, PartialEq, Eq)]
pub enum End {
    #[default]
    Complete,
    Truncated,
    Timeout(Duration),
    Failure(String),
}

#[derive(Debug, Default)]
pub struct Measurement {
    pub headers: Option<(Duration, StatusCode)>,
    pub elapsed: Duration,
    pub bytes: usize,
    pub end: End,
}

impl Measurement {
    pub fn truncated(&mut self, size: usize) -> bool {
        let room = BODY_LIMIT.saturating_sub(self.bytes);
        self.bytes += size.min(room);
        size > room
    }
}

#[derive(Clone, Copy)]
pub struct Run<'a> {
    pub transport: &'a str,
    pub url: &'a str,
    pub duration: Duration,
    pub concurrency: usize,
}

#[derive(Default)]
pub struct Tally {
    headers: Samples,
    completed: Samples,
    truncated: Samples,
    failed: Samples,
    ok: u64,
    bytes: u64,
    timeouts: u64,
    status_failures: u64,
    first_error: Option<String>,
}

struct Samples {
    nanos: Vec<u64>,
    count: u64,
    min: Duration,
    max: Duration,
    random: u64,
}

impl Default for Samples {
    fn default() -> Self {
        Self {
            nanos: Vec::new(),
            count: 0,
            min: Duration::MAX,
            max: Duration::ZERO,
            random: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl Samples {
    fn record(&mut self, value: Duration) {
        self.count += 1;
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        let nanos = u64::try_from(value.as_nanos()).unwrap_or(u64::MAX);
        if self.nanos.len() < MAX_SAMPLES {
            self.nanos.push(nanos);
            return;
        }
        let slot = self.next_random() % self.count;
        if let Some(sample) = usize::try_from(slot)
            .ok()
            .and_then(|slot| self.nanos.get_mut(slot))
        {
            *sample = nanos;
        }
    }

    const fn next_random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    fn percentiles(&self) -> [Duration; 5] {
        if self.count == 0 {
            return [Duration::ZERO; 5];
        }
        let mut sorted = self.nanos.clone();
        sorted.sort_unstable();
        let last = sorted.len().saturating_sub(1);
        let at = |percentile: usize| Duration::from_nanos(sorted[last * percentile / 100]);
        [self.min, at(50), at(95), at(99), self.max]
    }

    fn summary(&self, label: &str) -> String {
        let [min, p50, p95, p99, max] = self.percentiles().map(format);
        format!(
            "{label} min={min} p50={p50} p95={p95} p99={p99} max={max} count={}",
            self.count
        )
    }
}

impl Tally {
    pub fn record(&mut self, measured: Measurement) {
        let status = measured.headers.map(|(elapsed, status)| {
            self.headers.record(elapsed);
            self.status_failures += u64::from(!status.is_success());
            status
        });
        if measured.end == End::Truncated {
            self.truncated.record(measured.elapsed);
        }
        let error = match measured.end {
            End::Timeout(limit) => {
                self.timeouts += 1;
                format!("request timed out after {}", format(limit))
            }
            End::Failure(error) => error,
            End::Complete | End::Truncated => match status {
                Some(status) if status.is_success() => {
                    self.ok += 1;
                    self.bytes = self
                        .bytes
                        .saturating_add(u64::try_from(measured.bytes).unwrap_or(u64::MAX));
                    if measured.end == End::Complete {
                        self.completed.record(measured.elapsed);
                    }
                    return;
                }
                Some(status) => format!("status {}", status.as_u16()),
                None => "missing response headers".to_owned(),
            },
        };
        self.failed.record(measured.elapsed);
        self.first_error.get_or_insert(error);
    }

    pub const fn passed(&self) -> bool {
        self.ok > 0 && self.failed.count == 0
    }

    pub fn summary(&self, run: &Run<'_>, elapsed: Duration) -> Vec<String> {
        let Run {
            transport,
            url,
            duration,
            concurrency,
        } = *run;
        let seconds = elapsed.as_secs_f64();
        let ok = Duration::from_secs(self.ok).as_secs_f64();
        let rps = if seconds > 0.0 { ok / seconds } else { 0.0 };
        let mut lines = vec![
            format!(
                "transport={transport} url={url} duration={} concurrency={concurrency} total={} ok={} fail={} status_fail={} rps={rps:.2} bytes={} truncated={} timeouts={}",
                format(duration),
                self.ok + self.failed.count,
                self.ok,
                self.failed.count,
                self.status_failures,
                self.bytes,
                self.truncated.count,
                self.timeouts,
            ),
            self.completed.summary("latency"),
            self.headers.summary("header_latency"),
            self.failed.summary("failure_latency"),
            self.truncated.summary("truncated_latency"),
        ];
        if let Some(error) = &self.first_error {
            lines.push(format!("first_error={error}"));
        }
        lines
    }
}
