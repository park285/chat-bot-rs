use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::time::{Duration, SystemTime};

use chatbot_platform::mention_digest::MAX_CLAIM_ITEMS;
use chatbot_platform::plaintext::{
    MAX_DISPLAY_NAME_CHARS, MAX_DISPLAY_NAME_SCAN_BYTES, display_name,
};
use thiserror::Error;

use super::link::{LinkError, SourceLink};
use super::{
    limits::MAX_MARKDOWN_CHARS,
    model::{Claim, Item},
};

const UNKNOWN_SENDER: &str = "알 수 없는 사용자";
const MARKDOWN_SPECIAL: &[char] = &[
    '\\', '`', '*', '_', '{', '}', '[', ']', '(', ')', '#', '+', '-', '.', '!', '|', '>', '~', '=',
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum RenderError {
    #[error("mention digest requires at least one item")]
    NoItems,
    #[error("mention digest item count {} exceeds limit {}", .0, MAX_CLAIM_ITEMS)]
    TooManyItems(usize),
    #[error("build mention source link")]
    Link(#[source] LinkError),
    #[error(
        "mention digest body exceeds {} Unicode code points",
        MAX_MARKDOWN_CHARS
    )]
    TooLong,
}

pub fn render_digest<S: BuildHasher>(
    claim: &Claim,
    items: &[Item],
    canonical_names: &HashMap<String, String, S>,
) -> Result<String, RenderError> {
    match items.len() {
        0 => return Err(RenderError::NoItems),
        count if count > MAX_CLAIM_ITEMS => return Err(RenderError::TooManyItems(count)),
        _ => {}
    }
    let mut body = format!("**놓친 멘션 {}건**\n\n", items.len());
    for item in items {
        let link = SourceLink::resolve(
            &item.room_id,
            &item.source_message_id,
            &item.source_thread_id,
            item.source_thread_scope,
        )
        .map_err(RenderError::Link)?;
        let name = escape_display_name(&sender_name(item, canonical_names));
        let age = relative_time(claim.returned_at, item.mentioned_at);
        let _ = match link.url() {
            Some(url) => writeln!(body, "- {name} · {age} · [{}]({url})", link.label()),
            None => writeln!(body, "- {name} · {age} · {}", link.label()),
        };
    }
    if claim.remaining_count > 0 {
        let _ = writeln!(
            body,
            "\n아직 {}건이 남아 있습니다. 다음 활동 때 이어서 알려드립니다.",
            claim.remaining_count
        );
    }
    body.truncate(body.trim_end().len());
    if body.chars().nth(MAX_MARKDOWN_CHARS).is_some() {
        return Err(RenderError::TooLong);
    }
    Ok(body)
}

fn sender_name<S: BuildHasher>(
    item: &Item,
    canonical_names: &HashMap<String, String, S>,
) -> String {
    let canonical = canonical_names
        .get(&item.sender_user_id)
        .map_or("", |name| scanned_prefix(name).trim());
    let chosen = if canonical.is_empty() {
        item.sender_name_snapshot.as_str()
    } else {
        canonical
    };
    let sanitized = display_name(chosen);
    if sanitized.is_empty() {
        UNKNOWN_SENDER.to_owned()
    } else {
        sanitized
    }
}

fn scanned_prefix(name: &str) -> &str {
    &name[..name.floor_char_boundary(MAX_DISPLAY_NAME_SCAN_BYTES)]
}

pub fn escape_display_name(value: &str) -> String {
    if let (escaped, true) = escape_within(value, MAX_DISPLAY_NAME_CHARS) {
        return escaped.trim().to_owned();
    }
    let (escaped, _) = escape_within(value, MAX_DISPLAY_NAME_CHARS - 1);
    let mut shortened = escaped.trim().to_owned();
    shortened.push('\u{2026}');
    shortened
}

fn escape_within(value: &str, budget: usize) -> (String, bool) {
    let mut escaped = String::new();
    let mut rendered = 0;
    for character in value.chars() {
        let special = MARKDOWN_SPECIAL.contains(&character);
        let width = 1 + usize::from(special);
        if rendered + width > budget {
            return (escaped, false);
        }
        if special {
            escaped.push('\\');
        }
        escaped.push(character);
        rendered += width;
    }
    (escaped, true)
}

pub fn relative_time(returned_at: SystemTime, mentioned_at: SystemTime) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    let seconds = returned_at
        .duration_since(mentioned_at)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    match seconds {
        0..HOUR => format!("{}분 전", (seconds / MINUTE).max(1)),
        HOUR..DAY => format!("{}시간 전", seconds / HOUR),
        _ => format!("{}일 전", seconds / DAY),
    }
}
