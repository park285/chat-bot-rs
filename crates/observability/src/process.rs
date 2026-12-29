use std::fs;

use chatbot_platform::numeric::u64_to_f64;

use super::text::{self, Family};

const RESIDENT: Family = Family::gauge(
    "process_resident_memory_bytes",
    "Resident memory size in bytes.",
);
const CPU: Family = Family::counter(
    "process_cpu_seconds_total",
    "Total user and system CPU time spent in seconds.",
);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub(super) resident_bytes: Option<u64>,
    pub(super) cpu_seconds: Option<f64>,
}

pub async fn collect() -> Snapshot {
    tokio::task::spawn_blocking(sample)
        .await
        .unwrap_or_default()
}

pub fn sample() -> Snapshot {
    let resident_bytes = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| resident_bytes(&status));
    let cpu_seconds = fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|stat| cpu_seconds(&stat, u64_to_f64(rustix::param::clock_ticks_per_second())));
    Snapshot {
        resident_bytes,
        cpu_seconds,
    }
}

pub fn write(out: &mut String, snapshot: Snapshot) {
    if let Some(bytes) = snapshot.resident_bytes {
        text::gauge(out, &RESIDENT, &bytes.to_string());
    }
    if let Some(seconds) = snapshot.cpu_seconds {
        CPU.header(out);
        text::sample(
            out,
            CPU.name,
            "",
            &chatbot_platform::numeric::format_g(seconds),
        );
    }
}

pub fn resident_bytes(status: &str) -> Option<u64> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let mut fields = line.split_ascii_whitespace();
    let kibibytes: u64 = fields.next()?.parse().ok()?;
    (fields.next()? == "kB").then(|| kibibytes.checked_mul(1024))?
}

pub fn cpu_seconds(stat: &str, ticks_per_second: f64) -> Option<f64> {
    if !ticks_per_second.is_finite() || ticks_per_second <= 0.0 {
        return None;
    }
    let (_, after_command) = stat.rsplit_once(')')?;
    let mut fields = after_command.split_ascii_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    let ticks = user.checked_add(system)?;
    Some(u64_to_f64(ticks) / ticks_per_second)
}
