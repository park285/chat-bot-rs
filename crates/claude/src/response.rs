use chatbot_observability::analytics;
use serde_json::Value;
use thiserror::Error;

use chatbot_provider::ai::{
    Citation, CompletionRequest, CompletionResult, InputAccounting, token_usage,
};
use chatbot_provider::websearch::normalize_sources;
use llm::anthropic::{Error, Message, Usage, text_of};

const PAUSE_TURN: &str = "pause_turn";

pub fn paused(message: &Message) -> bool {
    message.stop_reason == PAUSE_TURN
}

pub struct Turn {
    message: Message,
    original_input: InputAccounting,
}

pub fn merge(turn: Option<&Turn>, mut message: Message) -> Turn {
    let Some(turn) = turn else {
        let original_input = if message.usage.input_reported {
            InputAccounting::Included
        } else {
            InputAccounting::Missing {
                included: message.usage.total_input(),
            }
        };
        return Turn {
            message,
            original_input,
        };
    };
    let previous = &turn.message;
    let mut content = Vec::with_capacity(previous.content.len() + message.content.len());
    content.extend_from_slice(&previous.content);
    content.append(&mut message.content);
    message.content = content;
    if message.model.is_empty() {
        message.model.clone_from(&previous.model);
    }
    let (total, next) = (&previous.usage, &mut message.usage);
    next.input_reported &= total.input_reported;
    next.output_reported &= total.output_reported;
    next.input = total.input.saturating_add(next.input);
    next.output = total.output.saturating_add(next.output);
    next.cache_read = sum(total.cache_read, next.cache_read);
    next.cache_creation = sum(total.cache_creation, next.cache_creation);
    next.web_search_requests = total
        .web_search_requests
        .saturating_add(next.web_search_requests);
    next.thinking = sum(total.thinking, next.thinking);
    Turn {
        message,
        original_input: turn.original_input,
    }
}

const fn sum(previous: Option<i64>, next: Option<i64>) -> Option<i64> {
    match (previous, next) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

pub fn partial(turn: &Turn, fallback_model: &str) -> CompletionResult {
    let message = &turn.message;
    let model = if message.model.is_empty() {
        fallback_model
    } else {
        &message.model
    };
    let usage = &message.usage;
    let input = usage.total_input();
    CompletionResult {
        text: message.visible_text().trim().to_owned(),
        usage: token_usage(llm::Usage {
            input: Some(input),
            output: Some(usage.output),
            total: Some(input.saturating_add(usage.output)),
            ..usage.normalized()
        }),
        usage_fields: chatbot_provider::ai::UsageFields {
            original_input: turn.original_input,
            total_derived: true,
        },
        usage_reported: usage.input_reported && usage.output_reported,
        model: model.to_owned(),
        web_search_calls: usage.web_search_requests,
        additional_cost_unknown: usage.web_search_requests > 0,
        ..CompletionResult::default()
    }
}

pub fn analytics_usage(usage: &Usage) -> analytics::Usage {
    analytics::Usage {
        reported: usage.input_reported && usage.output_reported,
        input: usage.total_input(),
        output: usage.output,
        cached_input: usage.cache_read.unwrap_or_default(),
        cache_write: usage.cache_creation.unwrap_or_default(),
        reasoning_output: usage.thinking.unwrap_or_default(),
    }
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
    turn: &Turn,
    fallback_model: &str,
) -> (CompletionResult, Option<Invalid>) {
    let message = &turn.message;
    let mut result = partial(turn, fallback_model);
    let invalid = message
        .validate(&result.text)
        .err()
        .map(|error| match error {
            Error::Refused => Invalid::Refused(refusal_category(message).to_owned()),
            Error::EmptyText => Invalid::EmptyText,
            _ => Invalid::StopReason(message.stop_reason.clone()),
        });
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
