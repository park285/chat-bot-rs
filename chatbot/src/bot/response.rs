mod citations;
mod labels;
mod locale;
mod parser;
mod renderer;

#[cfg(test)]
mod tests;

use std::fmt;

use crate::platform::plaintext;
use crate::youtube;

pub use labels::{LabelCatalog, Labels};
pub use locale::resolve_locale;
pub use parser::{Inspected, inspect, parse};
pub use renderer::{RenderContext, Renderer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Answer,
    Clarification,
    Refusal,
    Artifact,
}

impl Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::Clarification => "clarification",
            Self::Refusal => "refusal",
            Self::Artifact => "artifact",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "answer" => Some(Self::Answer),
            "clarification" => Some(Self::Clarification),
            "refusal" => Some(Self::Refusal),
            "artifact" => Some(Self::Artifact),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchStatus {
    NotApplicable,
    WebSearchUsed,
    WebSearchNoResults,
    Unavailable,
}

impl SearchStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotApplicable => "not_applicable",
            Self::WebSearchUsed => "web_search_used",
            Self::WebSearchNoResults => "web_search_no_results",
            Self::Unavailable => "web_search_unavailable",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artifact {
    pub format: String,
    pub file_name: String,
    pub language: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantResponse {
    pub response_mode: Mode,
    pub answer_body: String,
    pub artifact: Option<Artifact>,
    pub search_status: Option<SearchStatus>,
    pub sources: Vec<Source>,
    pub input_video_urls: Vec<String>,
}

impl AssistantResponse {
    pub fn normalize(&mut self) {
        self.answer_body = self.answer_body.trim().to_owned();
        if let Some(artifact) = &mut self.artifact {
            artifact.format = plaintext::lower(artifact.format.trim());
            artifact.file_name = artifact.file_name.trim().to_owned();
            artifact.language = plaintext::lower(artifact.language.trim());
        }
        for source in &mut self.sources {
            source.title = source.title.trim().to_owned();
            source.url = source.url.trim().to_owned();
        }
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        if self.answer_body.trim().is_empty() {
            return Err(Invalid::EmptyAnswerBody);
        }
        self.validate_artifact()?;
        for (index, source) in self.sources.iter().enumerate() {
            if source.title.is_empty() {
                return Err(Invalid::EmptySourceTitle(index));
            }
            if source.url.is_empty() {
                return Err(Invalid::EmptySourceUrl(index));
            }
        }
        Ok(())
    }

    const fn validate_artifact(&self) -> Result<(), Invalid> {
        let artifact = match (self.response_mode, &self.artifact) {
            (Mode::Artifact, Some(artifact)) => artifact,
            (Mode::Artifact, None) => return Err(Invalid::MissingArtifact),
            (_, Some(_)) => return Err(Invalid::UnexpectedArtifact),
            (_, None) => return Ok(()),
        };
        if artifact.format.is_empty() {
            return Err(Invalid::EmptyArtifactField("format"));
        }
        if artifact.file_name.is_empty() {
            return Err(Invalid::EmptyArtifactField("file_name"));
        }
        if artifact.content.is_empty() {
            return Err(Invalid::EmptyArtifactField("content"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    Mode(String),
    EmptyAnswerBody,
    UnexpectedArtifact,
    MissingArtifact,
    EmptyArtifactField(&'static str),
    EmptySourceTitle(usize),
    EmptySourceUrl(usize),
}

impl fmt::Display for Invalid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let artifact = "validate response artifact";
        match self {
            Self::Mode(mode) => write!(formatter, "invalid response_mode {mode:?}"),
            Self::EmptyAnswerBody => formatter.write_str("answer_body must not be empty"),
            Self::UnexpectedArtifact => write!(
                formatter,
                "{artifact}: artifact must be absent unless response_mode is artifact"
            ),
            Self::MissingArtifact => write!(
                formatter,
                "{artifact}: artifact is required for artifact response_mode"
            ),
            Self::EmptyArtifactField(field) => {
                write!(formatter, "{artifact}: artifact.{field} must not be empty")
            }
            Self::EmptySourceTitle(index) => {
                write!(formatter, "sources[{index}].title must not be empty")
            }
            Self::EmptySourceUrl(index) => {
                write!(formatter, "sources[{index}].url must not be empty")
            }
        }
    }
}

impl std::error::Error for Invalid {}

#[derive(Debug)]
pub enum Error {
    EmptyPayload,
    Json(serde_json::Error),
    ParseValidation(Invalid),
    RenderValidation(Invalid),
    LabelsNotFound(String),
    UnavailableStatusHidden,
    InputVideosHidden,
    InputVideo(youtube::Error),
    Read(&'static str, std::io::Error),
    Yaml(&'static str, yaml_serde::Error),
    EmptyCatalog,
    FallbackLocaleRequired,
    FallbackLabelsMissing(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let strict = "parse response strict json";
        match self {
            Self::EmptyPayload => formatter.write_str("parse response: empty payload"),
            Self::Json(_) => write!(formatter, "{strict}: unmarshal assistant response"),
            Self::ParseValidation(invalid) => {
                write!(
                    formatter,
                    "{strict}: validate assistant response: {invalid}"
                )
            }
            Self::RenderValidation(invalid) => write!(formatter, "render response: {invalid}"),
            Self::LabelsNotFound(locale) => {
                write!(
                    formatter,
                    "resolve labels: labels for locale {locale:?} not found"
                )
            }
            _ => self.fmt_render(formatter),
        }
    }
}

impl Error {
    fn fmt_render(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnavailableStatusHidden => formatter.write_str(
                "render response: unavailable search status must have a visible localized label",
            ),
            Self::InputVideosHidden => formatter
                .write_str("render response: input videos must have a visible localized section"),
            Self::InputVideo(youtube::Error::TooManyVideos) => {
                write!(
                    formatter,
                    "render response: {}",
                    youtube::Error::TooManyVideos
                )
            }
            Self::InputVideo(_) => formatter.write_str("render response: invalid input video"),
            _ => self.fmt_config(formatter),
        }
    }

    fn fmt_config(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(context, _) | Self::Yaml(context, _) => formatter.write_str(context),
            Self::EmptyCatalog => formatter.write_str("label catalog must not be empty"),
            Self::FallbackLocaleRequired => formatter
                .write_str("new renderer: load renderer config: fallback_locale is required"),
            Self::FallbackLabelsMissing(locale) => write!(
                formatter,
                "new renderer: labels for fallback_locale {locale:?} not found"
            ),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::InputVideo(youtube::Error::TooManyVideos) => None,
            Self::InputVideo(error) => Some(error),
            Self::Read(_, error) => Some(error),
            Self::Yaml(_, error) => Some(error),
            _ => None,
        }
    }
}

fn text(value: Option<String>) -> String {
    value.unwrap_or_default()
}
