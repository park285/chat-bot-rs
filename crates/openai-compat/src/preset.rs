#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;

use chatbot_observability::analytics::Billing;
use serde::de::{Deserializer, Error as _, IgnoredAny, MapAccess, Visitor};

use super::wire::{ContentPart, OutputItem};
use chatbot_provider::ai::TokenUsage;

const TOOL_CALL_KEYS: [&str; 3] = ["tool_calls", "function_call", "tool_call"];
const MESSAGE: &str = "message";
const OUTPUT_TEXT: &str = "output_text";
const COMPLETED: &str = "completed";
const FINAL_ANSWER: &str = "final_answer";
const WEB_SEARCH_CALL: &str = "web_search_call";

pub fn message_text<'a>(parts: impl Iterator<Item = &'a ContentPart>) -> String {
    let mut text = String::new();
    for part in parts.filter(|part| part.kind.as_str() == OUTPUT_TEXT) {
        text.push_str(part.text.as_str());
    }
    text.trim().to_owned()
}

pub struct Selection {
    pub text: String,
    pub provided: bool,
}

pub fn select_completion(output: &[&OutputItem]) -> Selection {
    let mut provided = false;
    let mut eligible = Vec::new();
    for item in output.iter().filter(|item| item.is(MESSAGE)) {
        let mut text = String::new();
        for part in item
            .parts()
            .filter(|part| part.kind.as_str() == OUTPUT_TEXT)
        {
            provided = true;
            text.push_str(part.text.as_str());
        }
        let candidate = text.trim();
        let status = item.status.as_str();
        let settled = status.is_empty() || status == COMPLETED;
        if !candidate.is_empty() && settled && !looks_like_tool_call_envelope(candidate) {
            eligible.push(*item);
        }
    }
    Selection {
        text: completion_text(&eligible),
        provided,
    }
}

fn completion_text(items: &[&OutputItem]) -> String {
    let mut fallback = None;
    for item in items {
        if !item.is(MESSAGE) || item.status.as_str() != COMPLETED {
            continue;
        }
        let text = message_text(item.parts());
        if text.is_empty() || looks_like_tool_call_envelope(&text) {
            continue;
        }
        if item.phase.as_str() == FINAL_ANSWER {
            return text;
        }
        fallback = Some(text);
    }
    fallback.unwrap_or_else(|| joined_unsettled(items))
}

fn joined_unsettled(items: &[&OutputItem]) -> String {
    let mut joined = String::new();
    for item in items
        .iter()
        .filter(|item| item.is(MESSAGE) && item.status.as_str().is_empty())
    {
        let text = message_text(item.parts());
        if text.is_empty() || looks_like_tool_call_envelope(&text) {
            continue;
        }
        for part in item
            .parts()
            .filter(|part| part.kind.as_str() == OUTPUT_TEXT)
        {
            joined.push_str(part.text.as_str());
        }
    }
    let joined = joined.trim();
    if looks_like_tool_call_envelope(joined) {
        String::new()
    } else {
        joined.to_owned()
    }
}

pub fn selected_message<'a>(output: &[&'a OutputItem], selected: &str) -> Option<&'a OutputItem> {
    let selected = selected.trim();
    if selected.is_empty() {
        return None;
    }
    let mut fallback = None;
    for item in output {
        if !item.is(MESSAGE)
            || item.status.as_str() != COMPLETED
            || message_text(item.parts()) != selected
        {
            continue;
        }
        if item.phase.as_str() == FINAL_ANSWER {
            return Some(item);
        }
        fallback = Some(*item);
    }
    fallback
}

pub fn looks_like_tool_call_envelope(text: &str) -> bool {
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return false;
    }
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
