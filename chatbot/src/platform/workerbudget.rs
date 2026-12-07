use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Waker};
use std::time::Duration;

use workercontract::ExecutorTracker;

use thiserror::Error;

#[cfg(test)]
mod tests;

pub const QUOTA_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
pub const MAX_REFERENCED_IMAGE_COUNT: u32 = 10;
pub const REFERENCED_IMAGE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);
pub const REFERENCED_IMAGE_DOWNLOAD_BUDGET: Duration = Duration::from_secs(30);
pub const IMAGE_COMMAND_EXECUTION_MARGIN: Duration = Duration::from_secs(15);
const MAX_DURATION: Duration = Duration::from_nanos(i64::MAX.unsigned_abs());

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum BudgetError {
    #[error("{key} must be positive: 0s")]
    NonPositiveTerm { key: &'static str },
    #[error("{key} must be positive; actual=0")]
    NonPositiveActual { key: &'static str },
    #[error("referenced image count must be positive: 0")]
    ZeroImageCount,
    #[error("referenced image count exceeds maximum: actual={actual} maximum={maximum}")]
    TooManyImages { actual: u32, maximum: u32 },
    #[error(
        "command ask timeout budget exceeds the maximum duration: AI_STREAM_TIMEOUT={stream} command.cleanup_timeout_ms={cleanup} WEB_SEARCH_GROUNDING_TIMEOUT={grounding}"
    )]
    AskBudgetOverflow {
        stream: u128,
        cleanup: u128,
        grounding: u128,
    },
    #[error(
        "command image download budget exceeds the maximum duration: image_count={image_count} image_download_timeout={download_timeout}"
    )]
    DownloadBudgetOverflow {
        image_count: u32,
        download_timeout: u128,
    },
    #[error(
        "command image timeout budget exceeds the maximum duration: download_budget={download_budget} IMAGE_VISION_TIMEOUT={vision} execution_margin={margin}"
    )]
    ImageBudgetOverflow {
        download_budget: u128,
        vision: u128,
        margin: u128,
    },
    #[error(
        "command.ask_timeout_ms must be >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms; actual={actual} required={required} (AI_STREAM_TIMEOUT={stream} + command.cleanup_timeout_ms={cleanup})"
    )]
    AskBelowMinimum {
        actual: u128,
        required: u128,
        stream: u128,
        cleanup: u128,
    },
    #[error(
        "command.ask_timeout_ms must be >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms + WEB_SEARCH_GROUNDING_TIMEOUT; actual={actual} required={required} (AI_STREAM_TIMEOUT={stream} + command.cleanup_timeout_ms={cleanup} + WEB_SEARCH_GROUNDING_TIMEOUT={grounding})"
    )]
    AskGroundedBelowMinimum {
        actual: u128,
        required: u128,
        stream: u128,
        cleanup: u128,
        grounding: u128,
    },
    #[error(
        "command.image_timeout_ms must be >= cumulative_image_download_budget + IMAGE_VISION_TIMEOUT + execution_margin; actual={actual} required={required} (cumulative_image_download_budget={download_budget} + IMAGE_VISION_TIMEOUT={vision} + execution_margin={margin})"
    )]
    ImageBelowMinimum {
        actual: u128,
        required: u128,
        download_budget: u128,
        vision: u128,
        margin: u128,
    },
    #[error("calculate command {kind} timeout budget")]
    Calculate {
        kind: &'static str,
        #[source]
        source: Box<Self>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskTimeoutBudget {
    pub stream: Duration,
    pub cleanup: Duration,
    pub grounding: Duration,
    pub minimum: Duration,
}

impl AskTimeoutBudget {
    pub fn new(
        stream: Duration,
        cleanup: Duration,
        grounding: Duration,
    ) -> Result<Self, BudgetError> {
        if stream.is_zero() {
            return Err(BudgetError::NonPositiveTerm {
                key: "AI_STREAM_TIMEOUT",
            });
        }
        if cleanup.is_zero() {
            return Err(BudgetError::NonPositiveTerm {
                key: "command.cleanup_timeout_ms",
            });
        }
        let minimum = bounded_sum(&[stream, cleanup, grounding]).ok_or_else(|| {
            BudgetError::AskBudgetOverflow {
                stream: millis_ceil(stream),
                cleanup: millis_ceil(cleanup),
                grounding: millis_ceil(grounding),
            }
        })?;
        Ok(Self {
            stream,
            cleanup,
            grounding,
            minimum,
        })
    }

    pub fn check(&self, ask: Duration) -> Result<(), BudgetError> {
        if ask.is_zero() {
            return Err(BudgetError::NonPositiveActual {
                key: "command.ask_timeout_ms",
            });
        }
        if ask >= self.minimum {
            return Ok(());
        }
        let (actual, required) = (millis_ceil(ask), millis_ceil(self.minimum));
        let (stream, cleanup) = (millis_ceil(self.stream), millis_ceil(self.cleanup));
        if self.grounding.is_zero() {
            return Err(BudgetError::AskBelowMinimum {
                actual,
                required,
                stream,
                cleanup,
            });
        }
        Err(BudgetError::AskGroundedBelowMinimum {
            actual,
            required,
            stream,
            cleanup,
            grounding: millis_ceil(self.grounding),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageTimeoutBudget {
    pub image_count: u32,
    pub download_timeout: Duration,
    pub download_budget: Duration,
    pub vision_timeout: Duration,
    pub execution_margin: Duration,
    pub minimum: Duration,
}

impl ImageTimeoutBudget {
    pub fn new(
        image_count: u32,
        download: Duration,
        vision: Duration,
    ) -> Result<Self, BudgetError> {
        if image_count < 1 {
            return Err(BudgetError::ZeroImageCount);
        }
        if image_count > MAX_REFERENCED_IMAGE_COUNT {
            return Err(BudgetError::TooManyImages {
                actual: image_count,
                maximum: MAX_REFERENCED_IMAGE_COUNT,
            });
        }
        if download.is_zero() {
            return Err(BudgetError::NonPositiveTerm {
                key: "image download timeout",
            });
        }
        if vision.is_zero() {
            return Err(BudgetError::NonPositiveTerm {
                key: "IMAGE_VISION_TIMEOUT",
            });
        }
        let download_total = download
            .checked_mul(image_count)
            .filter(|total| *total <= MAX_DURATION)
            .ok_or_else(|| BudgetError::DownloadBudgetOverflow {
                image_count,
                download_timeout: millis_ceil(download),
            })?;
        let download_budget = download_total.min(REFERENCED_IMAGE_DOWNLOAD_BUDGET);
        let minimum = bounded_sum(&[download_budget, vision, IMAGE_COMMAND_EXECUTION_MARGIN])
            .ok_or_else(|| BudgetError::ImageBudgetOverflow {
                download_budget: millis_ceil(download_budget),
                vision: millis_ceil(vision),
                margin: millis_ceil(IMAGE_COMMAND_EXECUTION_MARGIN),
            })?;
        Ok(Self {
            image_count,
            download_timeout: download,
            download_budget,
            vision_timeout: vision,
            execution_margin: IMAGE_COMMAND_EXECUTION_MARGIN,
            minimum,
        })
    }

    pub fn check(&self, image: Duration) -> Result<(), BudgetError> {
        if image.is_zero() {
            return Err(BudgetError::NonPositiveActual {
                key: "command.image_timeout_ms",
            });
        }
        if image >= self.minimum {
            return Ok(());
        }
        Err(BudgetError::ImageBelowMinimum {
            actual: millis_ceil(image),
            required: millis_ceil(self.minimum),
            download_budget: millis_ceil(self.download_budget),
            vision: millis_ceil(self.vision_timeout),
            margin: millis_ceil(self.execution_margin),
        })
    }
}

pub fn validate_ask_timeout(
    ask: Duration,
    stream: Duration,
    cleanup: Duration,
    grounding: Duration,
) -> Result<(), BudgetError> {
    AskTimeoutBudget::new(stream, cleanup, grounding)
        .map_err(|error| BudgetError::Calculate {
            kind: "ask",
            source: Box::new(error),
        })?
        .check(ask)
}

pub fn validate_image_timeout(image: Duration, vision: Duration) -> Result<(), BudgetError> {
    ImageTimeoutBudget::new(
        MAX_REFERENCED_IMAGE_COUNT,
        REFERENCED_IMAGE_DOWNLOAD_TIMEOUT,
        vision,
    )
    .map_err(|error| BudgetError::Calculate {
        kind: "image",
        source: Box::new(error),
    })?
    .check(image)
}

fn bounded_sum(parts: &[Duration]) -> Option<Duration> {
    parts
        .iter()
        .try_fold(Duration::ZERO, |sum, part| sum.checked_add(*part))
        .filter(|sum| *sum <= MAX_DURATION)
}

fn millis_ceil(value: Duration) -> u128 {
    value.as_millis() + u128::from(!value.subsec_nanos().is_multiple_of(1_000_000))
}

pub type WorkerHandle = Pin<Box<dyn Future<Output = ()> + Send>>;

pub fn start_workers(executor: &Arc<ExecutorTracker>, count: u64) -> WorkerHandle {
    let executor = Arc::clone(executor);
    let mut future = Box::pin(async move {
        let _guard = executor.start_workers(count);
        std::future::pending::<()>().await;
    });
    let mut context = Context::from_waker(Waker::noop());
    let _ = future.as_mut().poll(&mut context);
    future
}
