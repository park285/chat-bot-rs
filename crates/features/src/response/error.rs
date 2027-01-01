use std::fmt;

use chatbot_provider::youtube;
use thiserror::Error as DeriveError;

#[derive(Debug, Clone, PartialEq, Eq, DeriveError)]
pub enum Invalid {
    #[error("invalid response_mode {0:?}")]
    Mode(String),
    #[error("answer_body must not be empty")]
    EmptyAnswerBody,
    #[error("validate response artifact: artifact must be absent unless response_mode is artifact")]
    UnexpectedArtifact,
    #[error("validate response artifact: artifact is required for artifact response_mode")]
    MissingArtifact,
    #[error("validate response artifact: artifact.{0} must not be empty")]
    EmptyArtifactField(&'static str),
    #[error("sources[{0}].title must not be empty")]
    EmptySourceTitle(usize),
    #[error("sources[{0}].url must not be empty")]
    EmptySourceUrl(usize),
}

#[derive(Debug)]
pub enum Error {
    EmptyPayload,
    Json(serde_json::Error),
    ParseValidation(Invalid),
    RenderValidation(Invalid),
    LabelsNotFound(String),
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
            Self::Read(context, _) | Self::Yaml(context, _) => formatter.write_str(context),
            Self::EmptyCatalog => formatter.write_str("label catalog must not be empty"),
            Self::FallbackLocaleRequired => formatter
                .write_str("new renderer: load renderer config: fallback_locale is required"),
            Self::FallbackLabelsMissing(locale) => write!(
                formatter,
                "new renderer: labels for fallback_locale {locale:?} not found"
            ),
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
