use thiserror::Error;

use crate::{openaicompat, vertexai};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CreatorError {
    #[error("image client does not support image generation")]
    ImageGenerationUnsupported,
    #[error("grounding client does not support web search")]
    WebSearchUnsupported,
}

#[derive(Debug, Error)]
pub enum ProviderFailure {
    #[error(transparent)]
    OpenAi(#[from] openaicompat::Error),
    #[error(transparent)]
    Gemini(#[from] vertexai::ImageError),
}

impl ProviderFailure {
    pub const fn never_sent(&self) -> bool {
        match self {
            Self::OpenAi(error) => matches!(
                error,
                openaicompat::Error::BreakerOpen
                    | openaicompat::Error::InvalidRequest(_)
                    | openaicompat::Error::Unsupported(_)
                    | openaicompat::Error::Instructions(_)
            ),
            Self::Gemini(error) => error.never_sent(),
        }
    }
}

#[derive(Debug, Error)]
pub enum CreateError {
    #[error("image generation refused")]
    Refused,
    #[error("image generation returned no image")]
    NoImage,
    #[error("generated image has {0} bytes")]
    TooLarge(usize),
    #[error("image provider failed")]
    Provider(#[source] ProviderFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum GroundingError {
    #[error("image grounding deadline expired")]
    Deadline,
    #[error("image grounding web search was not observed")]
    NotObserved,
    #[error("image grounding request failed with provider status {0}")]
    Status(u16),
    #[error("image grounding request failed")]
    Request,
    #[error("image grounding brief rejected")]
    Brief(#[source] BriefError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BriefError {
    #[error("response size is out of bounds")]
    Size,
    #[error("response is malformed")]
    Malformed,
    #[error("{0} list is empty")]
    Empty(&'static str),
    #[error("{0} list is too long")]
    TooMany(&'static str),
    #[error("{0} is blank or too long")]
    Item(&'static str),
}
