use iris_client::RoomEventRecord;
use serde::Deserialize;

use crate::platform::jsonstrict::{self, JsonObject};
use crate::platform::plaintext;

pub const EVENT_PAGE_LIMIT: usize = 500;
pub const MAX_TOTAL_EVENTS: usize = 10_000;

const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const KST_OFFSET_SECONDS: i64 = 9 * SECONDS_PER_HOUR;
const UNIX_EPOCH_WEEKDAY: i64 = 4;
const KNOWN_MESSAGE_TYPES: [&str; 10] = [
    "text",
    "photo",
    "image",
    "video",
    "voice",
    "file",
    "emoticon",
    "reply",
    "multi_photo",
    "other",
];
const FILE_TYPES: [&str; 10] = [
    "2",
    "3",
    "12",
    "27",
    "photo",
    "image",
    "video",
    "voice",
    "file",
    "multi_photo",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeriodCounters {
    pub messages: u64,
    pub chars: u64,
    pub files: u64,
}

impl PeriodCounters {
    const fn add(&mut self, chars: u64, file: bool) {
        self.messages = self.messages.saturating_add(1);
        self.chars = self.chars.saturating_add(chars);
        if file {
            self.files = self.files.saturating_add(1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KstDay(i64);

impl KstDay {
    pub fn of_unix_ms(unix_ms: i64) -> Self {
        Self(KstClock::at(unix_ms).day)
    }
}

#[derive(Clone, Copy, Debug)]
struct KstClock {
    day: i64,
    hour: usize,
    weekday: usize,
}

impl KstClock {
    fn at(unix_ms: i64) -> Self {
        let local = unix_ms.div_euclid(1000) + KST_OFFSET_SECONDS;
        let day = local.div_euclid(SECONDS_PER_DAY);
        Self {
            day,
            hour: usize::try_from(local.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR)
                .unwrap_or_default(),
            weekday: usize::try_from((day + UNIX_EPOCH_WEEKDAY).rem_euclid(7)).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingEventTime {
    pub event_id: i64,
}

impl std::fmt::Display for MissingEventTime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "room event {}: room event createdAtMs is missing",
            self.event_id
        )
    }
}

impl std::error::Error for MissingEventTime {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub today: PeriodCounters,
    pub total: PeriodCounters,
    pub hourly: [u64; 24],
    pub weekday: [u64; 7],
}

impl Tally {
    pub fn record(
        &mut self,
        record: &RoomEventRecord,
        target_user_id: i64,
        today: KstDay,
    ) -> Result<(), MissingEventTime> {
        if record.user_id != target_user_id || !is_chat_message(&record.event_type) {
            return Ok(());
        }
        if record.created_at_ms <= 0 {
            return Err(MissingEventTime {
                event_id: record.id,
            });
        }
        let clock = KstClock::at(record.created_at_ms);
        let payload = Payload::decode(&record.payload);
        let text = payload.text.as_deref().unwrap_or_default().trim();
        let chars = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
        let file = is_file_event(&record.event_type, payload.attachment.as_deref());
        self.total.add(chars, file);
        self.hourly[clock.hour] = self.hourly[clock.hour].saturating_add(1);
        self.weekday[clock.weekday] = self.weekday[clock.weekday].saturating_add(1);
        if clock.day == today.0 {
            self.today.add(chars, file);
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
struct Payload {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    attachment: Option<String>,
}

impl Payload {
    fn decode(raw: &str) -> Self {
        jsonstrict::from_str::<JsonObject<Self>>(raw).map_or_default(|JsonObject(payload)| payload)
    }
}

fn normalized_type(event_type: &str) -> String {
    plaintext::lower(event_type.trim())
}

pub fn is_chat_message(event_type: &str) -> bool {
    let normalized = normalized_type(event_type);
    !normalized.is_empty()
        && (normalized.chars().all(|letter| letter.is_ascii_digit())
            || KNOWN_MESSAGE_TYPES.contains(&normalized.as_str()))
}

pub fn is_file_event(event_type: &str, attachment: Option<&str>) -> bool {
    attachment.is_some_and(|value| !value.trim().is_empty())
        && FILE_TYPES.contains(&normalized_type(event_type).as_str())
}
