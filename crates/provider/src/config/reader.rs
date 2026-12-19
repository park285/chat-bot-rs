use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::time::Duration;

use envutil::Env;

use zeroize::Zeroizing;

use super::Secret;

use chatbot_platform::errorchain::Chain;

#[cfg(test)]
mod tests;

const LIST_SEPARATORS: [char; 5] = [',', '\n', '\r', '\t', ' '];
const MAP_SEPARATORS: [char; 4] = [',', '\n', '\r', '\t'];
const MAX_SECONDS: i64 = i64::MAX / 1_000_000_000;

type StringMap = BTreeMap<String, String>;
type Entries = Vec<(String, String)>;

pub struct Reader<'a> {
    env: &'a Env,
    failures: Vec<String>,
    problems: Vec<String>,
}

fn copy_zeroizing(raw: &str) -> Zeroizing<String> {
    let mut copy = Zeroizing::new(String::with_capacity(raw.len()));
    copy.push_str(raw);
    copy
}

impl<'a> Reader<'a> {
    pub const fn new(env: &'a Env) -> Self {
        Self {
            env,
            failures: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn finish(self) -> Result<Vec<String>, Vec<String>> {
        if self.failures.is_empty() {
            Ok(self.problems)
        } else {
            Err(self.failures)
        }
    }

    pub fn fail(&mut self, key: &str, cause: impl Display) {
        self.failures.push(format!("load {key}: {cause}"));
    }

    pub fn problem(&mut self, message: impl Into<String>) {
        self.problems.push(message.into());
    }

    fn checked<T>(&mut self, key: &str, result: Result<T, envutil::Error>, fallback: T) -> T {
        result.unwrap_or_else(|error| {
            self.fail(key, Chain(&error));
            fallback
        })
    }

    pub fn string(&mut self, key: &str, default: &str) -> String {
        let value = self
            .env
            .parse::<String>(key)
            .map(|value| value.unwrap_or_else(|| default.to_owned()));
        self.checked(key, value, String::new())
    }

    pub fn lowercase(&mut self, key: &str, default: &str) -> String {
        self.string(key, default).to_lowercase()
    }

    pub fn path(&mut self, key: &str, default: &str) -> PathBuf {
        PathBuf::from(self.string(key, default))
    }

    pub fn int(&mut self, key: &str, default: i64) -> i64 {
        let value = self
            .env
            .parse::<i64>(key)
            .map(|value| value.unwrap_or(default));
        self.checked(key, value, default)
    }

    pub fn count(&mut self, key: &str, default: i64) -> u64 {
        let value = self.int(key, default);
        u64::try_from(value).unwrap_or_else(|_| {
            self.fail(key, format!("must not be negative, got {value}"));
            0
        })
    }

    pub fn flag(&mut self, key: &str, default: bool) -> bool {
        let value = self.env.bool(key).map(|value| value.unwrap_or(default));
        self.checked(key, value, default)
    }

    pub fn signed_duration(&mut self, key: &str, default: Duration) -> Option<i64> {
        let raw = self.string(key, "");
        if raw.is_empty() {
            return Some(i64::try_from(default.as_nanos()).unwrap_or(i64::MAX));
        }
        let parsed = chatbot_platform::duration::parse(&raw);
        if parsed.is_none() {
            self.fail(key, "invalid duration");
        }
        parsed
    }

    pub fn duration(&mut self, key: &str, default: Duration) -> Duration {
        let Some(nanos) = self.signed_duration(key, default) else {
            return Duration::ZERO;
        };
        u64::try_from(nanos).map_or_else(
            |_| {
                self.fail(key, "must not be negative");
                Duration::ZERO
            },
            Duration::from_nanos,
        )
    }

    pub fn seconds(&mut self, key: &str, default: Duration) -> Duration {
        let seconds = match self.env.parse::<i64>(key) {
            Ok(None) => return default,
            Ok(Some(seconds)) => Ok(seconds),
            Err(error) => Err(error),
        };
        let checked = match seconds {
            Err(error) => Err(format!("parse seconds: {error}", error = Chain(&error))),
            Ok(seconds) if seconds <= 0 => Err(format!("must be > 0 seconds, got {seconds}")),
            Ok(seconds) if seconds > MAX_SECONDS => {
                Err(format!("must be <= {MAX_SECONDS} seconds, got {seconds}"))
            }
            Ok(seconds) => Ok(Duration::from_secs(seconds.unsigned_abs())),
        };
        checked.unwrap_or_else(|cause| {
            self.fail(key, cause);
            default
        })
    }

    pub fn uint32(&mut self, key: &str, default: u32) -> u32 {
        match self.env.parse::<i64>(key) {
            Ok(None) => default,
            Ok(Some(value)) => u32::try_from(value).unwrap_or_else(|_| {
                self.fail(key, format!("must be between 0 and {}", u32::MAX));
                default
            }),
            Err(error) => {
                self.fail(key, format!("parse uint32: {error}", error = Chain(&error)));
                default
            }
        }
    }

    pub fn secret(&mut self, key: &str) -> Secret {
        let value = self
            .env
            .secret(key)
            .map(|secret| secret.map(|secret| copy_zeroizing(secret.expose())));
        Secret::from_zeroizing(self.checked(key, value, None).unwrap_or_default())
    }

    pub fn file_only_secret(&mut self, key: &str) -> Secret {
        match self.env.parse::<String>(key) {
            Ok(None) => {}
            Ok(Some(_)) => {
                self.fail(
                    key,
                    format!(
                        "{key} must be provided through {key}_FILE; inline values are not accepted"
                    ),
                );
                return Secret::default();
            }
            Err(error) => {
                self.fail(key, Chain(&error));
                return Secret::default();
            }
        }
        match self.env.secret(key) {
            Ok(value) => Secret::from_zeroizing(
                value.map_or_default(|secret| copy_zeroizing(secret.expose())),
            ),
            Err(error) => {
                self.fail(
                    key,
                    format!("resolve {key}_FILE: {error}", error = Chain(&error)),
                );
                Secret::default()
            }
        }
    }

    fn collection(&mut self, key: &str) -> Zeroizing<String> {
        let raw = self
            .env
            .secret(key)
            .map(|secret| secret.map(|secret| copy_zeroizing(secret.expose())));
        self.checked(key, raw, None).unwrap_or_default()
    }

    pub fn list(&mut self, key: &str) -> Vec<String> {
        let raw = self.collection(key);
        let mut values: Vec<String> = Vec::new();
        for part in raw.split(LIST_SEPARATORS).map(str::trim) {
            if !part.is_empty() && !values.iter().any(|seen| seen == part) {
                values.push(part.to_owned());
            }
        }
        values
    }

    pub fn map(&mut self, key: &str) -> StringMap {
        let raw = self.collection(key);
        parse_map(&raw).unwrap_or_else(|fault| {
            let cause = match fault {
                MapFault::Invalid(position) => {
                    format!("invalid entry #{position}")
                }
                MapFault::Duplicate(position) => {
                    format!("duplicate key at entry #{position}")
                }
            };
            self.fail(key, cause);
            BTreeMap::new()
        })
    }

    pub fn ordered_map(&mut self, key: &str) -> Entries {
        let raw = self.collection(key);
        parse_entries(&raw).unwrap_or_else(|cause| {
            self.fail(key, format!("parse {key}: {cause}"));
            Vec::new()
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MapFault {
    Invalid(usize),
    Duplicate(usize),
}

fn parse_map(raw: &str) -> Result<StringMap, MapFault> {
    let mut map = BTreeMap::new();
    let fields = raw.split(MAP_SEPARATORS).filter(|field| !field.is_empty());
    for (index, field) in fields.enumerate() {
        let field = field.trim();
        if field.is_empty() {
            continue;
        }
        let position = index + 1;
        let (key, value) = split_strict(field).ok_or(MapFault::Invalid(position))?;
        if map.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(MapFault::Duplicate(position));
        }
    }
    Ok(map)
}

fn split_strict(field: &str) -> Option<(&str, &str)> {
    let index = field.find([':', '='])?;
    if index == 0 || index + 1 >= field.len() {
        return None;
    }
    let (key, value) = (field[..index].trim(), field[index + 1..].trim());
    (!key.is_empty() && !value.is_empty()).then_some((key, value))
}

fn parse_entries(raw: &str) -> Result<Entries, String> {
    let mut entries = Entries::new();
    for field in raw.split(MAP_SEPARATORS).map(str::trim) {
        if field.is_empty() {
            continue;
        }
        let position = entries.len() + 1;
        let (key, value) =
            split_entry(field).map_err(|cause| format!("entry #{position}: {cause}"))?;
        if let Some(first) = entries.iter().position(|(seen, _)| seen == key) {
            return Err(format!(
                "entry #{position}: duplicate key of entry #{}",
                first + 1
            ));
        }
        entries.push((key.to_owned(), value.to_owned()));
    }
    Ok(entries)
}

fn split_entry(field: &str) -> Result<(&str, &str), &'static str> {
    let index = field
        .find([':', '='])
        .ok_or("missing ':' or '=' separator")?;
    let key = field[..index].trim();
    if key.is_empty() {
        return Err("empty key");
    }
    let value = field[index + 1..].trim();
    if value.is_empty() {
        return Err("empty value");
    }
    Ok((key, value))
}
