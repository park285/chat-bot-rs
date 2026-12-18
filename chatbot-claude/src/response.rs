use chatbot_observability::analytics;
use serde_json::Value;
use thiserror::Error;

use super::stream::{Message, Usage, text_of};
use chatbot_provider::ai::{
    Citation, CompletionRequest, CompletionResult, InputAccounting, TokenUsage,
};
use chatbot_provider::websearch::normalize_sources;

const PAUSE_TURN: &str = "pause_turn";

pub fn paused(message: &Message) -> bool {
    message.stop_reason == PAUSE_TURN
}

pub fn merge(turn: Option<&Message>, message: &Message) -> Message {
    let Some(turn) = turn else {
        return message.clone();
    };
    let mut merged = turn.clone();
    merged.content.extend(message.content.iter().cloned());
    merged.stop_reason.clone_from(&message.stop_reason);
    merged.stop_details.clone_from(&message.stop_details);
    let (total, next) = (&mut merged.usage, &message.usage);
    total.original_input = original_input(total);
    total.input_reported &= next.input_reported;
    total.output_reported &= next.output_reported;
    total.input = total.input.saturating_add(next.input);
    total.output = total.output.saturating_add(next.output);
    total.cache_read = total.cache_read.saturating_add(next.cache_read);
    total.cache_creation = total.cache_creation.saturating_add(next.cache_creation);
    total.web_search_requests = total
        .web_search_requests
        .saturating_add(next.web_search_requests);
    total.thinking = total.thinking.saturating_add(next.thinking);
    if !message.model.is_empty() {
        merged.model.clone_from(&message.model);
    }
    merged
}

pub fn partial(message: &Message, fallback_model: &str) -> CompletionResult {
    let model = if message.model.is_empty() {
        fallback_model
    } else {
        &message.model
    };
    let usage = &message.usage;
    let input = total_input(usage);
    CompletionResult {
        text: visible_text(message).trim().to_owned(),
        usage: TokenUsage {
            input,
            output: usage.output,
            total: input.saturating_add(usage.output),
            cached_input: usage.cache_read,
            cache_write: usage.cache_creation,
            reasoning_output: usage.thinking,
            ..TokenUsage::default()
        },
        usage_fields: chatbot_provider::ai::UsageFields {
            original_input: original_input(usage),
            total_derived: true,
        },
        usage_reported: usage.input_reported && usage.output_reported,
        model: model.to_owned(),
        web_search_calls: usage.web_search_requests,
        additional_cost_unknown: usage.web_search_requests > 0,
        ..CompletionResult::default()
    }
}

const fn original_input(usage: &Usage) -> InputAccounting {
    match usage.original_input {
        InputAccounting::Unspecified if usage.input_reported => InputAccounting::Included,
        InputAccounting::Unspecified => InputAccounting::Missing {
            included: total_input(usage),
        },
        accounted => accounted,
    }
}

pub const fn total_input(usage: &Usage) -> i64 {
    usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_creation)
}

pub const fn analytics_usage(usage: &Usage) -> analytics::Usage {
    analytics::Usage {
        reported: usage.input_reported && usage.output_reported,
        input: total_input(usage),
        output: usage.output,
        cached_input: usage.cache_read,
        cache_write: usage.cache_creation,
        reasoning_output: usage.thinking,
    }
}

fn visible_text(message: &Message) -> String {
    message
        .content
        .iter()
        .filter(|block| block.kind == "text")
        .map(|block| text_of(&block.raw, "text"))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum Invalid {
    #[error("refusal category {:?}: claude declined the request", .0)]
    Refused(String),
    #[error("terminal stop reason {:?}: claude response is invalid", .0)]
    StopReason(String),
    #[error("empty visible text: claude response is invalid")]
    EmptyText,
    #[error("required web search was not observed: claude response is invalid")]
    SearchMissing,
}

pub fn complete(
    request: &CompletionRequest,
    message: &Message,
    fallback_model: &str,
) -> (CompletionResult, Option<Invalid>) {
    let mut result = partial(message, fallback_model);
    let invalid = match message.stop_reason.as_str() {
        "refusal" => Some(Invalid::Refused(refusal_category(message).to_owned())),
        "end_turn" if result.text.is_empty() => Some(Invalid::EmptyText),
        "end_turn" => None,
        other => Some(Invalid::StopReason(other.to_owned())),
    };
    let invalid = invalid.or_else(|| {
        (request.web_search.required() && result.web_search_calls == 0)
            .then_some(Invalid::SearchMissing)
    });
    if invalid.is_none() && request.web_search.allowed() && result.web_search_calls > 0 {
        result.citations = citations(message);
    }
    (result, invalid)
}

fn refusal_category(message: &Message) -> &str {
    message
        .stop_details
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn citations(message: &Message) -> Vec<Citation> {
    let sources: Vec<Citation> = message
        .content
        .iter()
        .filter(|block| block.kind == "web_search_tool_result")
        .filter_map(|block| block.raw.get("content").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_object)
        .map(|item| Citation {
            title: text_of(item, "title").trim().to_owned(),
            url: text_of(item, "url").trim().to_owned(),
        })
        .collect();
    normalize_sources(&sources)
}
