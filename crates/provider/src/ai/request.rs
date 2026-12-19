use std::num::NonZeroU32;
use std::time::Duration;

use chatbot_platform::plaintext;
use hyper::body::Bytes;
use serde_json::{Map, Value};

use super::Message;
use super::attempt::Policy;

pub const REASONING_EFFORT_LOWEST: &str = "lowest";

pub fn specified(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

const IMAGE_MIME_PREFIX: &str = "image/";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionRequest {
    pub messages: Vec<Message>,
    pub input_images: Vec<InputImage>,
    pub videos: Vec<Video>,
    pub video_fps: Option<f64>,
    pub video_clip: Option<VideoClip>,
    pub cache_key: Option<String>,
    pub web_search: WebSearch,
    pub max_tool_calls: Option<NonZeroU32>,
    pub disable_retries: bool,
    pub reasoning_effort: Option<String>,
    pub model: Option<String>,
    pub response_format: Option<ResponseFormat>,
}

impl CompletionRequest {
    #[must_use]
    pub const fn attempt_policy(&self, policy: Policy) -> Policy {
        if self.disable_retries {
            policy.single()
        } else {
            policy
        }
    }

    pub fn has_agentic_video(&self) -> bool {
        self.videos
            .iter()
            .any(|video| video.processing == VideoProcessing::Agentic)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WebSearch {
    #[default]
    Disabled,
    Allowed,
    Required,
}

impl WebSearch {
    pub const fn allowed(self) -> bool {
        matches!(self, Self::Allowed | Self::Required)
    }

    pub const fn required(self) -> bool {
        matches!(self, Self::Required)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseFormat {
    pub name: String,
    pub schema: Map<String, Value>,
    pub strict: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoProcessing {
    #[default]
    Static,
    Agentic,
}

impl VideoProcessing {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Agentic => "agentic",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Video {
    pub url: String,
    pub processing: VideoProcessing,
    pub duration: Option<Duration>,
}

impl Video {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            processing: VideoProcessing::Static,
            duration: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoClip {
    start: Duration,
    end: Duration,
}

impl VideoClip {
    pub const fn new(start: Duration, end: Duration) -> Option<Self> {
        if end.is_zero() {
            None
        } else {
            Some(Self { start, end })
        }
    }

    pub const fn start(self) -> Duration {
        self.start
    }

    pub const fn end(self) -> Duration {
        self.end
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputImage {
    pub data: Bytes,
    pub mime_type: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InlineImageError {
    #[error("image input requires inline data")]
    MissingData,
    #[error("image input has invalid MIME type")]
    InvalidMimeType,
}

impl InputImage {
    pub fn inline_mime_type(&self) -> Result<&str, InlineImageError> {
        if self.data.is_empty() {
            return Err(InlineImageError::MissingData);
        }
        let mime_type = self.mime_type.trim();
        if plaintext::lower(mime_type).starts_with(IMAGE_MIME_PREFIX) {
            Ok(mime_type)
        } else {
            Err(InlineImageError::InvalidMimeType)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageGenerationRequest {
    pub prompt: String,
    pub instructions: Option<String>,
    pub model: Option<String>,
    pub size: Option<String>,
    pub quality: Option<String>,
    pub moderation: Option<String>,
    pub action: Option<String>,
    pub output_format: Option<String>,
    pub input_images: Vec<InputImage>,
    pub input_fidelity: Option<String>,
}
