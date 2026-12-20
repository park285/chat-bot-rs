use chatbot_platform::civil::civil_from_days;
use chatbot_platform::plaintext::strip_bidi_controls;
use time::OffsetDateTime;

use super::roster::RoomNames;
use chatbot_features::types::in_kst;

const MILLISECOND_EPOCH_THRESHOLD: i64 = 1_000_000_000_000;
const SECONDS_PER_DAY: i64 = 86_400;
const KST_OFFSET_SECONDS: i64 = 9 * 3_600;

pub const fn normalize_event_timestamp(timestamp: i64) -> i64 {
    if timestamp >= MILLISECOND_EPOCH_THRESHOLD || timestamp <= -MILLISECOND_EPOCH_THRESHOLD {
        timestamp / 1000
    } else {
        timestamp
    }
}

pub fn format_history_timestamp(timestamp: i64) -> String {
    let unix = normalize_event_timestamp(timestamp);
    if let Some(local) = OffsetDateTime::from_unix_timestamp(unix)
        .ok()
        .and_then(in_kst)
    {
        return format!(
            "{:02}{:02}{:02} {:02}:{:02}",
            local.year().unsigned_abs() % 100,
            u8::from(local.month()),
            local.day(),
            local.hour(),
            local.minute()
        );
    }
    let local = unix.saturating_add(KST_OFFSET_SECONDS);
    let (year, month, day) = civil_from_days(local.div_euclid(SECONDS_PER_DAY));
    let second_of_day = local.rem_euclid(SECONDS_PER_DAY);
    format!(
        "{:02}{month:02}{day:02} {:02}:{:02}",
        year.unsigned_abs() % 100,
        second_of_day / 3_600,
        second_of_day % 3_600 / 60
    )
}

pub fn display_nickname(value: &str) -> String {
    strip_bidi_controls(value).trim().to_owned()
}

pub fn history_display_value(value: &str, placeholder: &str) -> String {
    match display_nickname(value) {
        visible if visible.is_empty() => placeholder.to_owned(),
        visible => visible,
    }
}

pub fn designated_name_line(
    user_id: &str,
    nickname: &str,
    names: Option<&RoomNames>,
) -> Option<String> {
    let designated = display_nickname(names?.get(user_id.trim())?);
    (!designated.is_empty() && designated != display_nickname(nickname))
        .then(|| format!("고정닉 : [{designated}]"))
}
