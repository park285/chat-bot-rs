use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::mem;

use chatbot_features::profile::{HistoryEntry, normalize_event_timestamp};
use chatbot_features::types::in_kst;
use time::OffsetDateTime;

use super::display::display_or;
use super::events::{MAX_TOTAL_EVENTS, PeriodCounters, Tally};

pub const BAR_WIDTH: usize = 12;

const UNKNOWN_USER: &str = "알 수 없는 사용자";
const NO_RECORDS: &str = "집계된 기록이 없습니다.";
const NO_HISTORY: &str = "변경 이력이 없습니다.";
const NO_PREVIOUS: &str = "(이전 없음)";
const NO_CURRENT: &str = "(현재 없음)";
const NO_TIME: &str = "시간 정보 없음";
const WEEKDAYS: [&str; 7] = [
    "일요일",
    "월요일",
    "화요일",
    "수요일",
    "목요일",
    "금요일",
    "토요일",
];
const UNITS_PER_CELL: u128 = 8;
const PARTIAL_CELLS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
const FULL_CELL: &str = "█";
const EMPTY_CELL: &str = "　";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatStatsReport {
    pub nickname: String,
    pub tally: Tally,
    pub history: Vec<HistoryEntry>,
    pub truncated: bool,
}

pub fn render_chat_stats(report: &ChatStatsReport) -> String {
    let mut out = String::new();
    write_report(&mut out, report).expect("writing to a String cannot fail");
    out
}

fn write_report(out: &mut String, report: &ChatStatsReport) -> fmt::Result {
    write_overview(out, report)?;
    if report.truncated {
        let cap = u64::try_from(MAX_TOTAL_EVENTS).unwrap_or(u64::MAX);
        writeln!(out, "※ 최대 {}건 기준입니다.\n", grouped(cap))?;
    }
    out.push_str("════════ 시간대별 통계 ════════\n\n");
    write_hourly(out, &report.tally.hourly)?;
    out.push_str("\n\n════════ 요일별 통계 ════════\n\n");
    write_weekday(out, &report.tally.weekday)?;
    out.push_str("\n\n════════ 닉네임 이력 ════════\n\n");
    write_history(out, &report.history)
}

fn write_overview(out: &mut String, report: &ChatStatsReport) -> fmt::Result {
    let nickname = display_or(&report.nickname, UNKNOWN_USER);
    let (today, total) = (&report.tally.today, &report.tally.total);
    writeln!(out, "📊 {nickname}님의 채팅 통계 📊\n")?;
    out.push_str("════════ 일반 통계 ════════\n\n🔹 오늘 기록\n");
    writeln!(out, "  💬 채팅: {}회", grouped(today.messages))?;
    writeln!(out, "  🅰️ 글자: {}자", grouped(today.chars))?;
    writeln!(out, "  📁 파일: {}개\n", grouped(today.files))?;
    out.push_str("🔹 전체 기록\n");
    writeln!(out, "  💬 총 채팅: {}회", grouped(total.messages))?;
    writeln!(out, "  🔤 누적 글자: {}자", grouped(total.chars))?;
    writeln!(out, "  🅰️ 평균 글자: {}자", average(total))?;
    writeln!(out, "  📁 첨부 파일: {}개\n\n", grouped(total.files))
}

const fn hour_group(hour: usize) -> u8 {
    match hour {
        0..=4 => 0,
        5..=11 => 1,
        12..=17 => 2,
        _ => 3,
    }
}

fn write_hourly(out: &mut String, hourly: &[u64; 24]) -> fmt::Result {
    let max = hourly.iter().copied().max().unwrap_or_default();
    if max == 0 {
        out.push_str(NO_RECORDS);
        return Ok(());
    }
    let mut last_group = None;
    for (hour, &count) in hourly.iter().enumerate().filter(|(_, count)| **count > 0) {
        let group = hour_group(hour);
        if let Some(last) = last_group {
            out.push('\n');
            if last != group {
                out.push('\n');
            }
        }
        write!(out, "{:02}시  |  {}  ({}회)", hour, bar(count, max), count)?;
        last_group = Some(group);
    }
    Ok(())
}

fn write_weekday(out: &mut String, weekday: &[u64; 7]) -> fmt::Result {
    let max = weekday.iter().copied().max().unwrap_or_default();
    for (index, (name, &count)) in WEEKDAYS.iter().zip(weekday).enumerate() {
        if index > 0 {
            out.push('\n');
        }
        write!(out, "{}  |  {}  ({}회)", name, bar(count, max), count)?;
    }
    Ok(())
}

fn write_history(out: &mut String, history: &[HistoryEntry]) -> fmt::Result {
    let groups = Grouping::of(history);
    if groups.is_empty() {
        out.push_str(NO_HISTORY);
        return Ok(());
    }
    for (index, group) in groups.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        write!(out, "• {}", display_or(&group.root, NO_PREVIOUS))?;
        if group.timestamp > 0 {
            write!(out, " ({})", history_timestamp(group.timestamp))?;
        }
        for entry in &group.changes {
            write!(
                out,
                "\n    ↳ {} ({})",
                display_or(&entry.new_nickname, NO_CURRENT),
                history_timestamp(entry.timestamp)
            )?;
        }
    }
    Ok(())
}

pub fn history_timestamp(timestamp: i64) -> String {
    if timestamp <= 0 {
        return NO_TIME.to_owned();
    }
    OffsetDateTime::from_unix_timestamp(normalize_event_timestamp(timestamp))
        .ok()
        .and_then(in_kst)
        .map_or_else(
            || NO_TIME.to_owned(),
            |local| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    local.year(),
                    u8::from(local.month()),
                    local.day(),
                    local.hour(),
                    local.minute()
                )
            },
        )
}

fn exact_f64(value: u64) -> f64 {
    let high = u32::try_from(value >> 32).unwrap_or(u32::MAX);
    let low = u32::try_from(value & u64::from(u32::MAX)).unwrap_or(u32::MAX);
    f64::from(high).mul_add(4_294_967_296.0, f64::from(low))
}

fn average(total: &PeriodCounters) -> String {
    let mean = if total.messages == 0 {
        0.0
    } else {
        exact_f64(total.chars) / exact_f64(total.messages)
    };
    format!("{mean:.1}")
}

pub fn bar(count: u64, max: u64) -> String {
    let width = u128::try_from(BAR_WIDTH).unwrap_or(u128::MAX);
    let total_units = width * UNITS_PER_CELL;
    let filled = if count == 0 || max == 0 {
        0
    } else {
        let (count, max) = (u128::from(count), u128::from(max));
        ((count * total_units * 2 + max) / (max * 2)).min(total_units)
    };
    let full = usize::try_from(filled / UNITS_PER_CELL).unwrap_or(BAR_WIDTH);
    let partial = usize::try_from(filled % UNITS_PER_CELL).unwrap_or_default();
    let used = full + usize::from(partial > 0);
    let mut cells = FULL_CELL.repeat(full);
    cells.push_str(PARTIAL_CELLS[partial]);
    cells.push_str(&EMPTY_CELL.repeat(BAR_WIDTH - used));
    cells
}

pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let head = match digits.len() % 3 {
        0 => 3,
        rest => rest,
    };
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    text.push_str(&digits[..head.min(digits.len())]);
    for chunk in digits.as_bytes()[head.min(digits.len())..].chunks(3) {
        text.push(',');
        text.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    text
}

#[derive(Debug)]
struct Group<'h> {
    root: String,
    timestamp: i64,
    changes: Vec<&'h HistoryEntry>,
}

impl Group<'_> {
    fn rooted(root: &str, timestamp: i64) -> Self {
        Self {
            root: root.to_owned(),
            timestamp,
            changes: Vec::new(),
        }
    }
}

struct Grouping<'h> {
    groups: Vec<Group<'h>>,
    current: Group<'h>,
    name: String,
    seen: HashSet<String>,
}

impl<'h> Grouping<'h> {
    fn of(history: &'h [HistoryEntry]) -> Vec<Group<'h>> {
        let mut entries: Vec<&HistoryEntry> = history.iter().collect();
        entries.sort_by_key(|entry| normalize_event_timestamp(entry.timestamp));
        let Some(first) = entries.first() else {
            return Vec::new();
        };
        let root = first.old_nickname.trim();
        let mut grouping = Self {
            groups: Vec::new(),
            current: Group::rooted(root, 0),
            name: root.to_owned(),
            seen: HashSet::new(),
        };
        if !root.is_empty() {
            grouping.seen.insert(root.to_owned());
        }
        for entry in entries {
            grouping.apply(entry);
        }
        grouping.finish()
    }

    fn apply(&mut self, entry: &'h HistoryEntry) {
        let (old, new) = (entry.old_nickname.trim(), entry.new_nickname.trim());
        if !old.is_empty() && !self.name.is_empty() && old != self.name {
            self.restart(old, 0);
        }
        if !new.is_empty() && self.seen.contains(new) && new != self.name {
            self.restart(new, entry.timestamp);
            return;
        }
        self.current.changes.push(entry);
        if !new.is_empty() {
            self.rename(new);
        }
    }

    fn restart(&mut self, root: &str, timestamp: i64) {
        let finished = mem::replace(&mut self.current, Group::rooted(root, timestamp));
        self.close(finished);
        self.rename(root);
    }

    fn rename(&mut self, name: &str) {
        name.clone_into(&mut self.name);
        self.seen.insert(name.to_owned());
    }

    fn close(&mut self, group: Group<'h>) {
        if !group.root.trim().is_empty() || !group.changes.is_empty() {
            self.groups.push(group);
        }
    }

    fn finish(mut self) -> Vec<Group<'h>> {
        let last = mem::replace(&mut self.current, Group::rooted("", 0));
        self.close(last);
        self.groups
    }
}
