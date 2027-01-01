use std::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use tokio::time::Instant;

use super::{request::CompletionRequest, response::CompletionResult};

pub type Generation<'a> =
    Pin<Box<dyn Future<Output = Result<CompletionResult, GenerationError>> + Send + 'a>>;

pub type BoxError = Box<dyn Error + Send + Sync>;

pub type Counting<'a> = Pin<Box<dyn Future<Output = Result<u64, BoxError>> + Send + 'a>>;

pub type Estimating<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<Duration>, BoxError>> + Send + 'a>>;

pub trait Generator: Send + Sync {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a>;

    fn input_token_counter(&self) -> Option<&dyn InputTokenCounter> {
        None
    }

    fn video_estimator(&self) -> Option<&dyn VideoEstimator> {
        None
    }

    fn supports_video_input(&self) -> bool {
        false
    }
}

pub trait InputTokenCounter: Send + Sync {
    fn count_input_tokens<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
    ) -> Counting<'a>;
}

pub trait VideoEstimator: Send + Sync {
    fn estimate_video_durations<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
    ) -> Estimating<'a>;
}

#[derive(Debug, thiserror::Error)]
#[error("generate completion")]
pub struct GenerationError {
    pub result: Box<CompletionResult>,
    prior_work: bool,
    #[source]
    source: Box<dyn Error + Send + Sync>,
}

impl GenerationError {
    pub fn rejected(&self) -> bool {
        !self.prior_work
            && self.result.usage == chatbot_observability::analytics::TokenUsage::default()
            && self.result.text.is_empty()
            && self.result.web_search_calls == 0
            && !self.result.additional_cost_unknown
            && super::error::provider_status(self).is_some_and(super::error::StatusError::rejected)
    }

    pub const fn mark_prior_work(&mut self) {
        self.prior_work = true;
    }

    pub fn new(result: CompletionResult, source: impl Error + Send + Sync + 'static) -> Self {
        Self {
            result: Box::new(result),
            prior_work: false,
            source: Box::new(source),
        }
    }
}
