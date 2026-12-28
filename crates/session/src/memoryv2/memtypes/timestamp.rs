use std::fmt;
use std::time::SystemTime;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

const NANOS_PER_MILLI: u32 = 1_000_000;
const ZERO_DATE: Date = match Date::from_calendar_date(1, Month::January, 1) {
    Ok(date) => date,
    Err(_) => panic!("zero date is valid"),
};
const ZERO: OffsetDateTime = PrimitiveDateTime::new(ZERO_DATE, Time::MIDNIGHT).assume_utc();

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TimestampError {
    #[error("year outside of range [0,9999]")]
    YearOutOfRange,
    #[error("timestamp is not RFC 3339")]
    Syntax,
}

impl Default for Timestamp {
    fn default() -> Self {
        Self(ZERO)
    }
}

impl From<SystemTime> for Timestamp {
    fn from(time: SystemTime) -> Self {
        Self(OffsetDateTime::from(time))
    }
}

impl Timestamp {
    pub const ZERO: Self = Self(ZERO);

    pub fn is_zero(self) -> bool {
        self.0 == ZERO
    }

    #[must_use]
    pub fn truncate_millis(self) -> Self {
        let nanos = self.0.nanosecond();
        self.0
            .replace_nanosecond(nanos - nanos % NANOS_PER_MILLI)
            .map_or(self, Self)
    }

    #[must_use]
    pub fn truncate_seconds(self) -> Self {
        self.0.replace_nanosecond(0).map_or(self, Self)
    }

    pub const fn unix_seconds(self) -> i64 {
        self.0.unix_timestamp()
    }

    pub const fn unix_millis(self) -> i64 {
        self.0.unix_timestamp() * 1000 + (self.0.nanosecond() / NANOS_PER_MILLI) as i64
    }

    pub fn from_unix_millis(millis: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * i128::from(NANOS_PER_MILLI))
            .ok()
            .map(Self)
    }

    pub fn from_unix_seconds(seconds: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp(seconds).ok().map(Self)
    }

    pub fn format(self) -> Result<String, TimestampError> {
        self.0
            .format(&Rfc3339)
            .map_err(|_| TimestampError::YearOutOfRange)
    }

    pub fn parse(text: &str) -> Result<Self, TimestampError> {
        let bytes = text.as_bytes();
        if bytes.len() < 20
            || !layout_matches(bytes)
            || &bytes[17..19] == b"60"
            || bytes.ends_with(b"z")
        {
            return Err(TimestampError::Syntax);
        }
        OffsetDateTime::parse(text, &Rfc3339)
            .map(Self)
            .map_err(|_| TimestampError::Syntax)
    }
}

const fn layout_matches(bytes: &[u8]) -> bool {
    bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = self.format().map_err(serde::ser::Error::custom)?;
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(TimestampVisitor)
    }
}

struct TimestampVisitor;

impl Visitor<'_> for TimestampVisitor {
    type Value = Timestamp;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an RFC 3339 timestamp")
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
        Timestamp::parse(text).map_err(E::custom)
    }
}
