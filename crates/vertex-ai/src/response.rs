use chatbot_observability::analytics::{Billing, Usage};
use chatbot_platform::plaintext;
use gemini::generate::{Candidate, Chunk, GroundingMetadata, ModalityCount, UsageMetadata};
use serde_json::Value;

use super::error::{CompleteError, CompleteFailure, Invalid, ProviderError};
use super::request::Videos;
use chatbot_provider::ai::{Citation, CompletionRequest, CompletionResult, TokenUsage};
use chatbot_provider::websearch::normalize_sources;

pub const FINISH_STOP: &str = "STOP";
pub const FINISH_UNSPECIFIED: &str = "FINISH_REASON_UNSPECIFIED";
const GOOGLE_SEARCH_WEB: &str = "GOOGLE_SEARCH_WEB";
const GOOGLE_SEARCH_IMAGE: &str = "GOOGLE_SEARCH_IMAGE";
const MEDIA_PROCESSING: &str = "MEDIA_PROCESSING";
const VIDEO: &str = "VIDEO";
const AUDIO: &str = "AUDIO";

pub enum StreamFailure {
    Provider(ProviderError),
    Parse(Invalid),
}

#[derive(Default)]
struct Grounding {
    queries: usize,
    sources: Vec<Citation>,
}

#[derive(Default)]
struct Search {
    grounding: Option<Grounding>,
    tool_queries: usize,
}

impl Search {
    fn of(candidate: &Candidate) -> Self {
        let grounding = candidate
            .grounding_metadata
            .as_ref()
            .map(|metadata| Grounding {
                queries: metadata_queries(metadata),
                sources: metadata
                    .grounding_chunks
                    .iter()
                    .flatten()
                    .filter_map(|chunk| chunk.web.as_ref())
                    .map(|web| Citation {
                        title: web.title.trim().to_owned(),
                        url: web.uri.trim().to_owned(),
                    })
                    .collect(),
            });
        Self {
            grounding,
            tool_queries: tool_queries(candidate),
        }
    }

    fn merge(&mut self, chunk: Self) {
        if chunk.grounding.is_some() {
            self.grounding = chunk.grounding;
        }
        self.tool_queries += chunk.tool_queries;
    }

    fn calls(&self) -> i64 {
        let calls = self
            .grounding
            .as_ref()
            .map_or(self.tool_queries, |grounding| {
                self.tool_queries.max(grounding.queries)
            });
        i64::try_from(calls).unwrap_or(i64::MAX)
    }
}

pub const fn metadata_queries(metadata: &GroundingMetadata) -> usize {
    metadata.web_search_queries.len() + metadata.image_search_queries.len()
}

pub fn tool_queries(candidate: &Candidate) -> usize {
    candidate
        .content
        .iter()
        .flat_map(|content| content.parts.iter().flatten())
        .filter_map(|part| part.tool_call.as_ref())
        .filter(|call| {
            matches!(
                call.tool_type.as_str(),
                GOOGLE_SEARCH_WEB | GOOGLE_SEARCH_IMAGE
            )
        })
        .map(
            |call| match call.args.get("queries").and_then(Value::as_array) {
                Some(queries) if !queries.is_empty() => queries.len(),
                _ => 1,
            },
        )
        .sum()
}

#[derive(Default)]
struct Evidence {
    prompt: bool,
    navigated: bool,
}

impl Evidence {
    fn observe(&mut self, chunk: &Chunk) {
        if let Some(usage) = &chunk.usage_metadata {
            self.prompt |= has_tokens(&usage.prompt_tokens_details, VIDEO);
            self.navigated |= has_tokens(&usage.tool_use_prompt_tokens_details, VIDEO)
                || has_tokens(&usage.tool_use_prompt_tokens_details, AUDIO);
        }
        self.navigated |= chunk
            .candidates
            .iter()
            .flatten()
            .filter_map(|candidate| candidate.content.as_ref())
            .flat_map(|content| content.parts.iter().flatten())
            .filter_map(|part| part.tool_response.as_ref())
            .any(|response| response.tool_type == MEDIA_PROCESSING);
    }

    const fn check(&self, videos: &Videos) -> Option<Invalid> {
        if videos.has_static && !self.prompt {
            return Some(Invalid::StaticVideo);
        }
        if videos.has_agentic && !self.navigated {
            return Some(Invalid::AgenticVideo);
        }
        None
    }
}

fn has_tokens(details: &[Option<ModalityCount>], modality: &str) -> bool {
    details
        .iter()
        .flatten()
        .any(|detail| detail.modality == modality && detail.token_count > 0)
}

pub struct Streamed {
    result: CompletionResult,
    text: String,
    finish: String,
    search: Search,
    evidence: Evidence,
    counts: UsageMetadata,
}

impl Streamed {
    pub fn new(model: &str) -> Self {
        Self {
            result: CompletionResult {
                model: model.to_owned(),
                ..CompletionResult::default()
            },
            text: String::new(),
            finish: String::new(),
            search: Search::default(),
            evidence: Evidence::default(),
            counts: UsageMetadata::default(),
        }
    }

    pub const fn metered_usage(&self) -> Usage {
        analytics_usage(&self.result.usage, self.result.usage_reported)
    }

    pub const fn billing(&self) -> &Billing {
        &self.result.billing
    }

    pub fn search_calls(&self) -> i64 {
        self.search.calls()
    }

    pub fn progress_score(&self) -> (bool, i64, i64, usize) {
        let usage = &self.result.usage;
        let tokens = usage
            .input
            .saturating_add(usage.output)
            .saturating_add(usage.reasoning_output)
            .saturating_add(usage.tool_use_input)
            .max(usage.total);
        (
            self.result.usage_reported,
            tokens,
            self.search.calls(),
            self.text.len(),
        )
    }

    pub fn absorb(&mut self, chunk: &Chunk) -> Result<(), Invalid> {
        if let Some(usage) = &chunk.usage_metadata {
            self.counts.merge_counts(usage);
            let tokens = token_usage(Some(&self.counts));
            self.result.usage = tokens;
            self.result.usage_reported = self.counts.reported();
            self.result.usage_fields = chatbot_provider::ai::UsageFields {
                original_input: if self.counts.prompt_token_count.is_some() {
                    chatbot_provider::ai::InputAccounting::Included
                } else {
                    chatbot_provider::ai::InputAccounting::Missing {
                        included: tokens.input,
                    }
                },
                total_derived: self.counts.total_token_count.is_none(),
            };
            let tier = traffic_tier(&usage.traffic_type);
            if !tier.is_empty() {
                self.result.billing.service_tier = tier;
            }
        }
        self.evidence.observe(chunk);
        if !chunk.model_version.is_empty() {
            self.result.model.clone_from(&chunk.model_version);
        }
        let Some(Some(candidate)) = chunk.candidates.first() else {
            return blocked(chunk);
        };
        if !matches!(candidate.finish_reason.as_str(), "" | FINISH_UNSPECIFIED) {
            self.finish.clone_from(&candidate.finish_reason);
        }
        self.search.merge(Search::of(candidate));
        self.text.extend(visible_text(candidate));
        Ok(())
    }
}

fn blocked(chunk: &Chunk) -> Result<(), Invalid> {
    match chunk.prompt_feedback.as_ref() {
        Some(feedback) if !feedback.block_reason.is_empty() => {
            Err(Invalid::PromptBlocked(feedback.block_reason.clone()))
        }
        _ => Ok(()),
    }
}

fn visible_text(candidate: &Candidate) -> impl Iterator<Item = &str> {
    candidate
        .content
        .iter()
        .flat_map(|content| content.parts.iter().flatten())
        .filter(|part| !part.thought)
        .map(|part| part.text.as_str())
}

pub fn traffic_tier(traffic: &str) -> String {
    match traffic {
        "" | "TRAFFIC_TYPE_UNSPECIFIED" => String::new(),
        "ON_DEMAND" => "standard".to_owned(),
        "ON_DEMAND_PRIORITY" => "priority".to_owned(),
        "ON_DEMAND_FLEX" => "flex".to_owned(),
        "ON_DEMAND_OFFPEAK" => "offpeak".to_owned(),
        "PROVISIONED_THROUGHPUT" => "provisioned".to_owned(),
        other => plaintext::lower(other),
    }
}

pub fn token_usage(usage: Option<&UsageMetadata>) -> TokenUsage {
    let Some(usage) = usage else {
        return TokenUsage::default();
    };
    let input = i64::from(usage.prompt_token_count.unwrap_or_default());
    let output = i64::from(usage.candidates_token_count.unwrap_or_default());
    let reasoning_output = i64::from(usage.thoughts_token_count.unwrap_or_default());
    let tool_use_input = i64::from(usage.tool_use_prompt_token_count.unwrap_or_default());
    let total = usage
        .total_token_count
        .map_or_else(|| usage.component_total(), i64::from);
    TokenUsage {
        input,
        output,
        total,
        reasoning_output,
        tool_use_input,
        cached_input: usage.cached_content_token_count.unwrap_or_default().into(),
        cache_write: 0,
    }
}

pub const fn analytics_usage(usage: &TokenUsage, reported: bool) -> Usage {
    Usage {
        reported,
        input: usage.input.wrapping_add(usage.tool_use_input),
        output: usage.output.wrapping_add(usage.reasoning_output),
        cached_input: usage.cached_input,
        cache_write: usage.cache_write,
        reasoning_output: usage.reasoning_output,
    }
}

pub fn settle(
    request: &CompletionRequest,
    videos: &Videos,
    streamed: Streamed,
    read: Result<(), StreamFailure>,
) -> Result<CompletionResult, CompleteError> {
    let Streamed {
        mut result,
        text,
        finish,
        search,
        evidence,
        ..
    } = streamed;
    text.trim().clone_into(&mut result.text);
    let failure = match read {
        Err(StreamFailure::Provider(error)) => Some(CompleteFailure::Stream(error)),
        Err(StreamFailure::Parse(invalid)) => Some(CompleteFailure::Parse(invalid)),
        Ok(()) => validate(&result.text, &finish)
            .map(CompleteFailure::Validate)
            .or_else(|| evidence.check(videos).map(CompleteFailure::Video)),
    };
    if let Some(failure) = ground(request, &mut result, &search, failure) {
        return Err(CompleteError::new(result, failure));
    }
    result.input_video_urls.clone_from(&videos.urls);
    Ok(result)
}

pub fn interrupted(
    request: &CompletionRequest,
    streamed: Streamed,
    error: ProviderError,
) -> CompleteError {
    let Streamed {
        mut result,
        text,
        search,
        ..
    } = streamed;
    text.trim().clone_into(&mut result.text);
    count_searches(request, &mut result, &search);
    CompleteError::new(result, CompleteFailure::Stream(error))
}

fn validate(text: &str, finish: &str) -> Option<Invalid> {
    if finish != FINISH_STOP {
        return Some(Invalid::FinishReason(finish.to_owned()));
    }
    text.is_empty().then_some(Invalid::EmptyText)
}

fn count_searches(
    request: &CompletionRequest,
    result: &mut CompletionResult,
    search: &Search,
) -> bool {
    let allowed = request.web_search.allowed();
    if allowed {
        result.web_search_calls = search.calls();
        result.additional_cost_unknown = result.web_search_calls > 0;
    }
    allowed
}

fn ground(
    request: &CompletionRequest,
    result: &mut CompletionResult,
    search: &Search,
    failure: Option<CompleteFailure>,
) -> Option<CompleteFailure> {
    if !count_searches(request, result, search) || failure.is_some() {
        return failure;
    }
    if request.web_search.required() && result.web_search_calls == 0 {
        return Some(CompleteFailure::Grounding(Invalid::SearchMissing));
    }
    if let Some(grounding) = &search.grounding
        && result.web_search_calls > 0
    {
        result.citations = normalize_sources(&grounding.sources);
    }
    None
}
