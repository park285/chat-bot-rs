use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use thiserror::Error;

use super::text::{self, Family};
use crate::platform::hostport;

pub const MAX_INFO_BYTES: usize = 64 * 1024;
pub const OBSERVATION_MAX_AGE: Duration = Duration::from_secs(32);

const USED: u16 = 1;
const RSS: u16 = 2;
const LIMIT: u16 = 4;
const POLICY: u16 = 8;
const EVICTED: u16 = 16;
const OOM: u16 = 32;
const AOF: u16 = 64;
const REQUIRED_FIELDS: u16 = USED | RSS | LIMIT | POLICY | EVICTED | AOF;
const REQUIRED_SECTIONS: u8 = 15;

const SUCCESS: Family = Family::gauge(
    "chat_bot_valkey_observation_success",
    "Whether the latest Valkey observation succeeded and is at most 32 seconds old.",
);
const LAST_SUCCESS: Family = Family::gauge(
    "chat_bot_valkey_observation_last_success_timestamp_seconds",
    "Unix timestamp of the last successful Valkey observation, or zero before any success.",
);
const NODE_INFO: Family = Family::gauge(
    "chat_bot_valkey_node_info",
    "Endpoint of the observed Valkey node.",
);
const EVICTED_KEYS: Family = Family::counter(
    "chat_bot_valkey_evicted_keys_total",
    "Server evicted keys since Valkey statistics were reset.",
);
const OOM_ERRORS: Family = Family::counter(
    "chat_bot_valkey_oom_errors_total",
    "Server OOM errors since Valkey error statistics were reset.",
);
const MEMORY_USED: Family = Family::gauge(
    "chat_bot_valkey_memory_used_bytes",
    "Valkey used memory in bytes.",
);
const MEMORY_RSS: Family = Family::gauge(
    "chat_bot_valkey_memory_rss_bytes",
    "Valkey process resident memory in bytes.",
);
const MEMORY_LIMIT: Family = Family::gauge(
    "chat_bot_valkey_memory_limit_bytes",
    "Valkey maxmemory in bytes; zero means no configured limit.",
);
const NOEVICTION: Family = Family::gauge(
    "chat_bot_valkey_noeviction",
    "Whether the observed Valkey maxmemory policy is noeviction.",
);
const AOF_ENABLED: Family = Family::gauge(
    "chat_bot_valkey_aof_enabled",
    "Whether AOF persistence is enabled on the observed node.",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum InfoError {
    #[error("valkey INFO reply exceeds the observation size limit")]
    Oversized,
    #[error("valkey observation unavailable")]
    Malformed,
    #[error("valkey observation endpoint is not a bounded host:port")]
    Endpoint,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeInfo {
    pub used_bytes: u64,
    pub rss_bytes: u64,
    pub limit_bytes: u64,
    pub evicted_keys: u64,
    pub oom_errors: u64,
    pub noeviction: bool,
    pub aof_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub wall: SystemTime,
    pub monotonic: Instant,
}

impl Moment {
    pub fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            monotonic: Instant::now(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    Memory,
    Stats,
    Errorstats,
    Persistence,
    #[default]
    Other,
}

impl Section {
    fn named(name: &str) -> Self {
        match name {
            "Memory" => Self::Memory,
            "Stats" => Self::Stats,
            "Errorstats" => Self::Errorstats,
            "Persistence" => Self::Persistence,
            _ => Self::Other,
        }
    }

    const fn bit(self) -> u8 {
        match self {
            Self::Memory => 1,
            Self::Stats => 2,
            Self::Errorstats => 4,
            Self::Persistence => 8,
            Self::Other => 0,
        }
    }
}

pub fn parse_info(info: &str) -> Result<NodeInfo, InfoError> {
    if info.len() > MAX_INFO_BYTES {
        return Err(InfoError::Oversized);
    }
    let mut parser = Parser::default();
    for line in info.strip_prefix("txt:").unwrap_or(info).split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line.is_empty() {
            parser.line(line)?;
        }
    }
    parser.finish()
}

#[derive(Default)]
struct Parser {
    node: NodeInfo,
    section: Section,
    sections: u8,
    fields: u16,
}

impl Parser {
    fn line(&mut self, line: &str) -> Result<(), InfoError> {
        if let Some(name) = line.strip_prefix("# ") {
            return self.enter(Section::named(name));
        }
        let (key, value) = line.split_once(':').ok_or(InfoError::Malformed)?;
        let bit = self.field(key, value)?;
        if self.fields & bit != 0 {
            return Err(InfoError::Malformed);
        }
        self.fields |= bit;
        Ok(())
    }

    const fn enter(&mut self, section: Section) -> Result<(), InfoError> {
        if self.sections & section.bit() != 0 {
            return Err(InfoError::Malformed);
        }
        self.sections |= section.bit();
        self.section = section;
        Ok(())
    }

    fn field(&mut self, key: &str, value: &str) -> Result<u16, InfoError> {
        match (self.section, key) {
            (Section::Memory, _) => self.memory(key, value),
            (Section::Stats, "evicted_keys") => {
                self.node.evicted_keys = number(value)?;
                Ok(EVICTED)
            }
            (Section::Errorstats, _) => self.error_stat(key, value),
            (Section::Persistence, "aof_enabled") => {
                self.node.aof_enabled = match value {
                    "0" => false,
                    "1" => true,
                    _ => return Err(InfoError::Malformed),
                };
                Ok(AOF)
            }
            _ => Ok(0),
        }
    }

    fn memory(&mut self, key: &str, value: &str) -> Result<u16, InfoError> {
        let (target, bit) = match key {
            "used_memory" => (&mut self.node.used_bytes, USED),
            "used_memory_rss" => (&mut self.node.rss_bytes, RSS),
            "maxmemory" => (&mut self.node.limit_bytes, LIMIT),
            "maxmemory_policy" => {
                if value.is_empty() || value.contains([' ', '\t', '\r', '\n']) {
                    return Err(InfoError::Malformed);
                }
                self.node.noeviction = value == "noeviction";
                return Ok(POLICY);
            }
            _ => return Ok(0),
        };
        *target = number(value)?;
        Ok(bit)
    }

    fn error_stat(&mut self, key: &str, value: &str) -> Result<u16, InfoError> {
        if key == "errorstat_ERRORSTATS_DISABLED" {
            return Err(InfoError::Malformed);
        }
        if !key.starts_with("errorstat_") {
            return Ok(0);
        }
        let count = number(value.strip_prefix("count=").ok_or(InfoError::Malformed)?)?;
        if key != "errorstat_OOM" {
            return Ok(0);
        }
        self.node.oom_errors = count;
        Ok(OOM)
    }

    const fn finish(self) -> Result<NodeInfo, InfoError> {
        let complete =
            self.sections == REQUIRED_SECTIONS && self.fields & REQUIRED_FIELDS == REQUIRED_FIELDS;
        if complete {
            Ok(self.node)
        } else {
            Err(InfoError::Malformed)
        }
    }
}

fn number(value: &str) -> Result<u64, InfoError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InfoError::Malformed);
    }
    value.parse().map_err(|_| InfoError::Malformed)
}

pub fn bounded_endpoint(endpoint: &str) -> bool {
    let printable = endpoint
        .bytes()
        .all(|byte| byte.is_ascii_graphic() && byte != b'"' && byte != b'\\');
    printable
        && hostport::split(endpoint).is_ok_and(|(host, port)| !host.is_empty() && !port.is_empty())
}

#[derive(Clone)]
struct Current {
    node: NodeInfo,
    endpoint: String,
}

#[derive(Default)]
struct State {
    current: Option<Current>,
    last_success: Option<Moment>,
}

#[derive(Default)]
pub(super) struct ValkeyState(Mutex<State>);

impl ValkeyState {
    pub fn observe(&self, info: &str, endpoint: &str, at: Moment) -> Result<(), InfoError> {
        let parsed = parse_info(info).and_then(|node| {
            if bounded_endpoint(endpoint) {
                Ok(node)
            } else {
                Err(InfoError::Endpoint)
            }
        });
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match parsed {
            Ok(node) => {
                state.current = Some(Current {
                    node,
                    endpoint: endpoint.to_owned(),
                });
                state.last_success = Some(at);
                Ok(())
            }
            Err(error) => {
                state.current = None;
                Err(error)
            }
        }
    }

    pub fn unavailable(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .current = None;
    }

    pub fn write(&self, out: &mut String, now: Moment) {
        let (current, last_success) = {
            let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            (state.current.clone(), state.last_success)
        };
        let fresh = current.filter(|_| {
            last_success.is_some_and(|last| {
                now.monotonic.saturating_duration_since(last.monotonic) <= OBSERVATION_MAX_AGE
            })
        });
        text::gauge(out, &SUCCESS, if fresh.is_some() { "1" } else { "0" });
        let timestamp = last_success.map_or(0, |last| unix_seconds(last.wall));
        text::gauge(out, &LAST_SUCCESS, &timestamp.to_string());
        if let Some(current) = fresh {
            write_node(out, &current);
        }
    }
}

fn unix_seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

const fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn write_node(out: &mut String, current: &Current) {
    let labels = text::labels(&[("valkey_endpoint", &current.endpoint)]);
    let node = current.node;
    for (family, value) in [
        (&NODE_INFO, 1),
        (&EVICTED_KEYS, node.evicted_keys),
        (&OOM_ERRORS, node.oom_errors),
    ] {
        family.header(out);
        text::sample(out, family.name, &labels, &value.to_string());
    }
    for (family, value) in [
        (&MEMORY_USED, node.used_bytes.to_string()),
        (&MEMORY_RSS, node.rss_bytes.to_string()),
        (&MEMORY_LIMIT, node.limit_bytes.to_string()),
        (&NOEVICTION, flag(node.noeviction).to_owned()),
        (&AOF_ENABLED, flag(node.aof_enabled).to_owned()),
    ] {
        text::gauge(out, family, &value);
    }
}
