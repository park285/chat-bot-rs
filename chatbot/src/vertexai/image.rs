use std::num::NonZeroU32;

use base64ct::{Base64, Encoding as _};
use hyper::body::Bytes;
use serde_json::{Map, Value, json};
use thiserror::Error;
use tokio::time::Instant;

use super::error::{ProviderError, RequestFailure};
use super::request::{BuildError, Kind};
use super::response::{analytics_usage, token_usage, traffic_tier};
use super::stream::{Candidate, Chunk, ModalityCount, UsageMetadata};
use super::{Client, api_failure, status_failure, unfinished_provider};
use crate::ai::attempt::{self, Failed, Probe};
use crate::ai::exchange::{BodyError, Meter, outcome, read_limited};
use crate::ai::{ImageGenerationResult, InlineImageError, InputImage, TokenUsage};
use crate::platform::analytics::{Billing, ImageUsage, Observation};
use crate::platform::jsonstrict::JsonObject;
use crate::platform::mediatype::parse_media_type;
use crate::platform::plaintext;
use iris_client::MediaContentType;

const GENERATE_METHOD: &str = "generateContent";
const MAX_IMAGE_BODY_BYTES: usize = 48 << 20;
const FINISH_STOP: &str = "STOP";
const FINISH_UNSPECIFIED: &str = "FINISH_REASON_UNSPECIFIED";
const GOOGLE_SEARCH_WEB: &str = "GOOGLE_SEARCH_WEB";
const GOOGLE_SEARCH_IMAGE: &str = "GOOGLE_SEARCH_IMAGE";
const DEFAULT_MIME: &str = "image/png";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageThinkingLevel {
    Minimal,
    #[default]
    Medium,
    High,
}

impl ImageThinkingLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match plaintext::lower(value.trim()).as_str() {
            "minimal" => Some(Self::Minimal),
            "" | "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "MINIMAL",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
        }
    }
}

pub struct ImageRequest<'a> {
    pub prompt: &'a str,
    pub instructions: Option<&'a str>,
    pub model: Option<&'a str>,
    pub size: Option<&'a str>,
    pub aspect_ratio: Option<&'a str>,
    pub thinking_level: ImageThinkingLevel,
    pub search_grounding: bool,
    pub input_images: &'a [InputImage],
    pub operation: &'static str,
}

#[derive(Debug, Error)]
pub enum ImageError {
    #[error("build vertex ai image request")]
    Build(#[source] BuildError),
    #[error("vertex ai image provider failed")]
    Provider(#[source] ProviderError),
    #[error("vertex ai image generation refused ({0})")]
    Refused(String),
    #[error("vertex ai image generation returned no image")]
    NoImage,
    #[error("vertex ai image response exceeds {0} bytes")]
    TooLarge(usize),
    #[error("vertex ai image response is invalid: {0}")]
    Invalid(String),
}

impl ImageError {
    pub const fn never_sent(&self) -> bool {
        matches!(
            self,
            Self::Build(_)
                | Self::Provider(
                    ProviderError::Token(_) | ProviderError::Request(RequestFailure::Model)
                )
        )
    }
}

struct BuiltImage {
    model: String,
    body: Bytes,
}

struct ImageCall<'a> {
    built: &'a BuiltImage,
    operation: &'static str,
    search_grounding: bool,
    deadline: Instant,
}

struct PartialObservation {
    model: String,
    usage: TokenUsage,
    usage_reported: bool,
    billing: Billing,
    search_calls: i64,
}

struct ParsedFailure {
    error: ImageError,
    partial: Option<PartialObservation>,
}

impl ParsedFailure {
    fn plain(error: ImageError) -> Box<Self> {
        Box::new(Self {
            error,
            partial: None,
        })
    }

    fn with_partial(error: ImageError, partial: PartialObservation) -> Box<Self> {
        Box::new(Self {
            error,
            partial: Some(partial),
        })
    }
}

struct DecodedImage {
    data: Vec<u8>,
    mime_type: String,
}

struct ExtractedParts {
    text: String,
    image: Option<DecodedImage>,
}

struct CandidateImage {
    text: String,
    data: Vec<u8>,
    mime_type: String,
}

type ImageOutcome = Result<(ImageGenerationResult, i64), Box<ParsedFailure>>;

impl Client {
    pub async fn generate_image(
        &self,
        request: &ImageRequest<'_>,
        deadline: Instant,
    ) -> Result<ImageGenerationResult, ImageError> {
        let built = build_image(request, &self.model, self.kind).map_err(ImageError::Build)?;
        let call = ImageCall {
            built: &built,
            operation: request.operation,
            search_grounding: request.search_grounding,
            deadline,
        };
        let mut policy = self.policy.without_hedge();
        policy.max_attempts = NonZeroU32::MIN;
        policy.header_timeout = deadline.saturating_duration_since(Instant::now());
        attempt::run(policy, deadline, self.label(call.operation), |probe| {
            self.image_attempt(&call, probe)
        })
        .await
        .map_err(|failed| match failed {
            Failed::Provider(error) => error,
            unfinished => ImageError::Provider(unfinished_provider(&unfinished)),
        })
    }

    async fn image_attempt(
        &self,
        call: &ImageCall<'_>,
        probe: Probe,
    ) -> Result<ImageGenerationResult, ImageError> {
        let mut meter = Meter::start(
            self.recorder.as_ref(),
            Observation::start(
                self.provider(),
                &call.built.model,
                &self.region,
                call.operation,
            ),
            probe.abandonment(),
        );
        let outcome_result = self.image_exchange(call, &probe).await;
        record_image_meter(&mut meter, &outcome_result);
        let settled = outcome_result
            .map(|(result, _)| result)
            .map_err(|failure| failure.error);
        meter.finish(outcome(&settled));
        settled
    }

    async fn image_exchange(&self, call: &ImageCall<'_>, probe: &Probe) -> ImageOutcome {
        let url = self
            .url(&call.built.model, GENERATE_METHOD, false)
            .map_err(|failure| {
                ParsedFailure::plain(ImageError::Provider(ProviderError::Request(failure)))
            })?;
        let mut response = self
            .send(&url, call.built.body.clone(), call.deadline)
            .await
            .map_err(|error| ParsedFailure::plain(ImageError::Provider(error)))?;
        let status = response.status();
        probe.headers(status.as_u16());
        if !status.is_success() {
            return Err(ParsedFailure::plain(ImageError::Provider(
                status_failure(response).await,
            )));
        }
        let raw = read_limited(&mut response, MAX_IMAGE_BODY_BYTES, Some(probe))
            .await
            .map_err(|error| match error {
                BodyError::TooLarge => {
                    ParsedFailure::plain(ImageError::TooLarge(MAX_IMAGE_BODY_BYTES))
                }
                other @ BodyError::Transport(_) => ParsedFailure::plain(ImageError::Provider(
                    ProviderError::Request(RequestFailure::Body(other)),
                )),
            })?;
        parse_response(
            &raw,
            status.as_u16(),
            &call.built.model,
            call.search_grounding,
        )
    }
}

fn record_image_meter(meter: &mut Meter, result: &ImageOutcome) {
    match result {
        Ok((image, search_calls)) => {
            let searches = *search_calls;
            meter.observe(|observation| {
                observation.model.clone_from(&image.model);
                observation.billing = image.billing.clone();
                observation.search_requests = searches;
                observation.additional_cost_unknown = searches > 0;
            });
            meter.set_usage(analytics_usage(&image.usage, image.usage_reported));
        }
        Err(failure) => {
            if let Some(partial) = &failure.partial {
                meter.observe(|observation| {
                    observation.model.clone_from(&partial.model);
                    observation.billing = partial.billing.clone();
                    observation.search_requests = partial.search_calls;
                    observation.additional_cost_unknown = partial.search_calls > 0;
                });
                meter.set_usage(analytics_usage(&partial.usage, partial.usage_reported));
            }
        }
    }
}

fn build_image(
    request: &ImageRequest<'_>,
    default_model: &str,
    kind: Kind,
) -> Result<BuiltImage, BuildError> {
    let model = selected_model(request.model, default_model)?;
    let parts = build_parts(request.prompt, request.input_images)?;
    let body = build_body(request, &parts, kind);
    let encoded =
        serde_json::to_vec(&Value::Object(body)).expect("vertex ai image request body serializes");
    Ok(BuiltImage {
        model: model.to_owned(),
        body: Bytes::from(encoded),
    })
}

fn selected_model<'a>(requested: Option<&'a str>, default: &'a str) -> Result<&'a str, BuildError> {
    let model = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.trim());
    if model.is_empty() {
        return Err(BuildError::ModelRequired);
    }
    Ok(model)
}

fn build_parts(prompt: &str, images: &[InputImage]) -> Result<Vec<Value>, BuildError> {
    let prompt = prompt.trim();
    let mut parts = Vec::with_capacity(1 + images.len());
    if !prompt.is_empty() {
        parts.push(json!({"text": prompt}));
    }
    for (index, image) in images.iter().enumerate() {
        let mime_type =
            normalize_input_mime(image).map_err(|source| BuildError::Image { index, source })?;
        parts.push(json!({"inlineData": {
            "data": Base64::encode_string(&image.data),
            "mimeType": mime_type,
        }}));
    }
    if parts.is_empty() {
        return Err(BuildError::ImageNeedsUser);
    }
    Ok(parts)
}

fn build_generation_config(request: &ImageRequest<'_>) -> Map<String, Value> {
    let mut generation = Map::new();
    generation.insert("responseModalities".to_owned(), json!(["TEXT", "IMAGE"]));
    generation.insert(
        "thinkingConfig".to_owned(),
        json!({
            "thinkingLevel": request.thinking_level.as_str(),
            "includeThoughts": false,
        }),
    );
    let mut image_config = Map::new();
    if let Some(size) = request
        .size
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        image_config.insert("imageSize".to_owned(), json!(size));
    }
    if let Some(ratio) = request
        .aspect_ratio
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        image_config.insert("aspectRatio".to_owned(), json!(ratio));
    }
    if !image_config.is_empty() {
        generation.insert("imageConfig".to_owned(), Value::Object(image_config));
    }
    generation
}

fn build_body(request: &ImageRequest<'_>, parts: &[Value], kind: Kind) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert(
        "contents".to_owned(),
        json!([{"role": "user", "parts": parts}]),
    );
    body.insert(
        "generationConfig".to_owned(),
        Value::Object(build_generation_config(request)),
    );
    if let Some(instructions) = request
        .instructions
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body.insert(
            "systemInstruction".to_owned(),
            json!({"role": "user", "parts": [{"text": instructions}]}),
        );
    }
    if request.search_grounding {
        body.insert(
            "tools".to_owned(),
            json!([{"googleSearch": {"searchTypes": {"webSearch": {}, "imageSearch": {}}}}]),
        );
        if kind == Kind::Gemini {
            body.insert(
                "toolConfig".to_owned(),
                json!({"includeServerSideToolInvocations": true}),
            );
        }
    }
    body
}

fn parse_response(
    raw: &[u8],
    status: u16,
    requested_model: &str,
    search_grounding: bool,
) -> ImageOutcome {
    let chunk = decode_chunk(raw, status)?;
    let partial = build_partial(&chunk, requested_model, search_grounding);
    if let Some(feedback) = chunk.prompt_feedback.as_ref()
        && !feedback.block_reason.is_empty()
    {
        return Err(ParsedFailure::with_partial(
            ImageError::Refused(feedback.block_reason.clone()),
            partial,
        ));
    }
    let Some(Some(candidate)) = chunk.candidates.first() else {
        return Err(ParsedFailure::with_partial(ImageError::NoImage, partial));
    };
    let CandidateImage {
        text,
        data: image_data,
        mime_type,
    } = match extract_candidate_image(candidate) {
        Ok(extracted) => extracted,
        Err(error) => return Err(ParsedFailure::with_partial(error, partial)),
    };
    let search_calls = partial.search_calls;
    Ok((
        ImageGenerationResult {
            usage: partial.usage,
            usage_reported: partial.usage_reported,
            billing: partial.billing,
            text,
            image_data,
            mime_type,
            model: partial.model,
        },
        search_calls,
    ))
}

fn decode_chunk(raw: &[u8], status: u16) -> Result<Chunk, Box<ParsedFailure>> {
    let parsed: Option<JsonObject<Chunk>> = serde_json::from_slice(raw)
        .map_err(|_| ParsedFailure::plain(ImageError::Invalid("malformed JSON body".to_owned())))?;
    let Some(JsonObject(mut chunk)) = parsed else {
        return Err(ParsedFailure::plain(ImageError::Invalid(
            "empty JSON null response".to_owned(),
        )));
    };
    if let Some(api) = chunk.take_error() {
        let error = api_failure(
            crate::ai::StatusError::new(super::OPERATION, status),
            Some(&api),
        );
        return Err(ParsedFailure::plain(ImageError::Provider(error)));
    }
    Ok(chunk)
}

fn build_partial(
    chunk: &Chunk,
    requested_model: &str,
    search_grounding: bool,
) -> PartialObservation {
    let model = if chunk.model_version.is_empty() {
        requested_model.to_owned()
    } else {
        chunk.model_version.clone()
    };
    let search_calls = if search_grounding {
        chunk
            .candidates
            .first()
            .and_then(Option::as_ref)
            .map_or(0, search_count)
    } else {
        0
    };
    PartialObservation {
        model,
        usage: token_usage(chunk.usage_metadata.as_ref()),
        usage_reported: chunk.usage_metadata.is_some(),
        billing: extract_billing(chunk.usage_metadata.as_ref()),
        search_calls,
    }
}

fn extract_candidate_image(candidate: &Candidate) -> Result<CandidateImage, ImageError> {
    let finish = candidate.finish_reason.as_str();
    if is_refusal_finish(finish) {
        return Err(ImageError::Refused(finish.to_owned()));
    }
    if matches!(finish, "NO_IMAGE" | "IMAGE_OTHER") {
        return Err(ImageError::NoImage);
    }
    let ExtractedParts { text, image } = extract_parts(candidate)?;
    let terminal_ok = matches!(finish, "" | FINISH_STOP | FINISH_UNSPECIFIED);
    let no_image_finish = terminal_ok || matches!(finish, "MAX_TOKENS" | "OTHER");
    let Some(DecodedImage { data, mime_type }) = image else {
        return Err(if no_image_finish {
            ImageError::NoImage
        } else {
            ImageError::Invalid(format!("terminal finish reason {finish}"))
        });
    };
    if !terminal_ok {
        return Err(ImageError::Invalid(format!(
            "terminal finish reason {finish}"
        )));
    }
    Ok(CandidateImage {
        text,
        data,
        mime_type,
    })
}

fn extract_billing(metadata: Option<&UsageMetadata>) -> Billing {
    let Some(metadata) = metadata else {
        return Billing::default();
    };
    let service_tier = traffic_tier(&metadata.traffic_type);
    let image_output = modality_tokens(&metadata.candidates_tokens_details, "IMAGE");
    let has_usage = image_output > 0
        || metadata.prompt_token_count > 0
        || metadata.candidates_token_count > 0
        || metadata.thoughts_token_count > 0;
    let image = has_usage.then(|| ImageUsage {
        text_input: modality_tokens(&metadata.prompt_tokens_details, "TEXT"),
        image_input: modality_tokens(&metadata.prompt_tokens_details, "IMAGE"),
        image_output: Some(image_output),
    });
    Billing {
        service_tier,
        billable_search_requests: None,
        image,
    }
}

fn modality_tokens(details: &[Option<ModalityCount>], modality: &str) -> i64 {
    details
        .iter()
        .flatten()
        .filter(|detail| detail.modality == modality && detail.token_count > 0)
        .fold(0_i64, |sum, detail| {
            sum.saturating_add(i64::from(detail.token_count))
        })
}

fn search_count(candidate: &Candidate) -> i64 {
    let metadata_queries = candidate.grounding_metadata.as_ref().map_or(0, |metadata| {
        metadata.web_search_queries.len() + metadata.image_search_queries.len()
    });
    let tool_queries: usize = candidate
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
        .sum();
    i64::try_from(metadata_queries.max(tool_queries)).unwrap_or(i64::MAX)
}

fn is_refusal_finish(reason: &str) -> bool {
    matches!(
        reason,
        "SAFETY"
            | "IMAGE_SAFETY"
            | "PROHIBITED_CONTENT"
            | "IMAGE_PROHIBITED_CONTENT"
            | "BLOCKLIST"
            | "SPII"
            | "RECITATION"
            | "IMAGE_RECITATION"
    )
}

fn extract_parts(candidate: &Candidate) -> Result<ExtractedParts, ImageError> {
    let mut text = String::new();
    let mut selected: Option<(&str, String)> = None;
    for part in candidate
        .content
        .iter()
        .flat_map(|content| content.parts.iter().flatten())
        .filter(|part| !part.thought)
    {
        if !part.text.is_empty() {
            text.push_str(&part.text);
        }
        if let Some(inline) = &part.inline_data
            && !inline.data.trim().is_empty()
            && let Some(mime) = normalize_output_mime(&inline.mime_type)
        {
            selected = Some((inline.data.as_str(), mime));
        }
    }
    let image = match selected {
        Some((data, mime_type)) => {
            let decoded = decode_base64(data)
                .ok_or_else(|| ImageError::Invalid("invalid base64 inline image".to_owned()))?;
            Some(DecodedImage {
                data: decoded,
                mime_type,
            })
        }
        None => None,
    };
    Ok(ExtractedParts {
        text: text.trim().to_owned(),
        image,
    })
}

fn normalize_input_mime(image: &InputImage) -> Result<&'static str, InlineImageError> {
    if image.data.is_empty() {
        return Err(InlineImageError::MissingData);
    }
    let declared = image.mime_type.trim();
    let raw = if declared.is_empty() {
        sniff_image_bytes(&image.data)
    } else {
        declared
    };
    let media_type = parse_media_type(raw).map_err(|_| InlineImageError::InvalidMimeType)?;
    match media_type.as_str() {
        "image/png" => Ok("image/png"),
        "image/jpeg" | "image/jpg" => Ok("image/jpeg"),
        "image/webp" => Ok("image/webp"),
        _ => Err(InlineImageError::InvalidMimeType),
    }
}

fn sniff_image_bytes(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if data.len() >= 14 && data.starts_with(b"RIFF") && &data[8..14] == b"WEBPVP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

fn decode_base64(raw: &str) -> Option<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.contains(['\r', '\n']) {
        let compact: String = trimmed
            .chars()
            .filter(|letter| !matches!(letter, '\r' | '\n'))
            .collect();
        return Base64::decode_vec(&compact).ok();
    }
    Base64::decode_vec(trimmed).ok()
}

fn normalize_output_mime(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(DEFAULT_MIME.to_owned());
    }
    let normalized = parse_media_type(trimmed).ok()?;
    if !normalized.starts_with("image/") {
        return None;
    }
    MediaContentType::parse(&normalized)
        .ok()
        .map(|parsed| parsed.as_str().to_owned())
}
