#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;

use chatbot_observability::analytics::Billing;
use serde::de::{Deserializer, Error as _, IgnoredAny, MapAccess, Visitor};

use super::wire::OutputItem;
use chatbot_provider::ai::TokenUsage;

const TOOL_CALL_KEYS: [&str; 3] = ["tool_calls", "function_call", "tool_call"];
const MESSAGE: &str = "message";
const OUTPUT_TEXT: &str = "output_text";
const COMPLETED: &str = "completed";
const FINAL_ANSWER: &str = "final_answer";
const WEB_SEARCH_CALL: &str = "web_search_call";

fn output_texts(item: &OutputItem) -> impl Iterator<Item = &str> {
    item.parts()
        .filter(|part| part.kind.as_str() == OUTPUT_TEXT)
        .map(|part| part.text.as_str())
}

fn message_text<'a>(first: &str, second: &str, rest: impl Iterator<Item = &'a str>) -> String {
    let mut joined = String::with_capacity(first.len() + second.len());
    joined.push_str(first);
    joined.push_str(second);
    joined.extend(rest);
    joined
}

fn completed_text(item: &OutputItem) -> Option<String> {
    let mut parts = output_texts(item);
    let first = parts.next()?;
    let Some(second) = parts.next() else {
        return visible_text(first).map(str::to_owned);
    };
    visible_owned(message_text(first, second, parts))
}

fn visible_text(text: &str) -> Option<&str> {
    let trimmed = text.trim_matches(|c: char| c <= '\u{3000}' && c.is_whitespace());
    (!trimmed.is_empty() && !is_tool_call_envelope(trimmed)).then_some(trimmed)
}

fn visible_owned(text: String) -> Option<String> {
    let trimmed = visible_text(&text)?;
    Some(if trimmed.len() == text.len() {
        text
    } else {
        trimmed.to_owned()
    })
}

pub struct Selection<'a> {
    pub text: String,
    pub provided: bool,
    pub message: Option<&'a OutputItem>,
}

pub fn select_completion<'a>(output: &[&'a OutputItem]) -> Selection<'a> {
    let completed = output
        .iter()
        .copied()
        .filter(|item| item.status.as_str() == COMPLETED && item.is(MESSAGE));
    let finals = completed
        .clone()
        .filter(|item| item.phase.as_str() == FINAL_ANSWER);
    let fallback = completed
        .rev()
        .filter(|item| item.phase.as_str() != FINAL_ANSWER);
    for item in finals.chain(fallback) {
        if let Some(text) = completed_text(item) {
            return Selection {
                text,
                provided: true,
                message: Some(item),
            };
        }
    }
    select_drafts(output)
}

fn select_drafts<'a>(output: &[&'a OutputItem]) -> Selection<'a> {
    let mut provided = false;
    let mut joined = Cow::Borrowed("");
    for item in output.iter().filter(|item| item.is(MESSAGE)) {
        let mut parts = output_texts(item);
        let Some(first) = parts.next() else {
            continue;
        };
        provided = true;
        if !item.status.as_str().is_empty() {
            continue;
        }
        let text = match parts.next() {
            None => Cow::Borrowed(first),
            Some(second) => Cow::Owned(message_text(first, second, parts)),
        };
        if visible_text(&text).is_none() {
            continue;
        }
        if joined.is_empty() {
            joined = text;
        } else {
            joined.to_mut().push_str(&text);
        }
    }
    let text = match joined {
        Cow::Borrowed(raw) => raw.trim().to_owned(),
        Cow::Owned(raw) => visible_owned(raw).unwrap_or_default(),
    };
    Selection {
        text,
        provided,
        message: None,
    }
}

pub fn looks_like_tool_call_envelope(text: &str) -> bool {
    is_tool_call_envelope(text.trim())
}

fn is_tool_call_envelope(trimmed: &str) -> bool {
    trimmed.starts_with('{') && has_tool_call_key(trimmed)
}

fn has_tool_call_key(trimmed: &str) -> bool {
    let found = Cell::new(false);
    let mut deserializer = serde_json::Deserializer::from_str(trimmed);
    deserializer.deserialize_map(KeyScan(&found)).is_err() && found.get()
}

struct KeyScan<'a>(&'a Cell<bool>);

impl<'de> Visitor<'de> for KeyScan<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if TOOL_CALL_KEYS.contains(&key.as_str()) {
                self.0.set(true);
                return Err(A::Error::custom("tool call envelope"));
            }
            if !seen.insert(key) {
                return Err(A::Error::custom("duplicate object member name"));
            }
            map.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }
}

pub fn token_usage(usage: Option<&super::wire::ResponseUsage>) -> TokenUsage {
    let Some(usage) = usage else {
        return TokenUsage::default();
    };
    let input = usage.input_tokens_details.0.as_ref();
    let output = usage.output_tokens_details.0.as_ref();
    TokenUsage {
        input: usage.input_tokens.value(),
        output: usage.output_tokens.value(),
        total: usage.total_tokens.value(),
        cached_input: input.map_or(0, |details| details.cached_tokens.value()),
        cache_write: input.map_or(0, |details| details.cache_write_tokens.value()),
        reasoning_output: output.map_or(0, |details| details.reasoning_tokens.value()),
        tool_use_input: 0,
    }
}

pub fn usage_reported(usage: Option<&super::wire::ResponseUsage>) -> bool {
    usage.is_some_and(|usage| usage.input_tokens.0.is_some() && usage.output_tokens.0.is_some())
}

pub fn completed_search_calls(output: &[&OutputItem]) -> i64 {
    let count = output
        .iter()
        .filter(|item| item.is(WEB_SEARCH_CALL) && item.status.as_str() == COMPLETED)
        .count();
    i64::try_from(count).unwrap_or(i64::MAX)
}

pub fn billing(service_tier: &str, output: &[&OutputItem]) -> (Billing, bool) {
    let mut searches = 0_i64;
    let mut unknown = false;
    let mut search_unknown = false;
    for item in output {
        match item.kind.as_str() {
            MESSAGE | "reasoning" => {}
            WEB_SEARCH_CALL if item.status.as_str() != COMPLETED => search_unknown = true,
            WEB_SEARCH_CALL => match item
                .action
                .0
                .as_ref()
                .map_or("", |action| action.kind.as_str())
            {
                "search" => searches += 1,
                "open_page" | "find_in_page" => {}
                _ => search_unknown = true,
            },
            _ => unknown = true,
        }
    }
    let billing = Billing {
        service_tier: service_tier.to_owned(),
        billable_search_requests: (!search_unknown).then_some(searches),
        image: None,
    };
    (billing, unknown || search_unknown)
}
