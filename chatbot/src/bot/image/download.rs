use std::fmt;

use tokio::time::{Instant, timeout_at};

use super::route::Sources;
use super::{Controller, DOWNLOAD_FAILED, FILE_ANALYSIS_UNSUPPORTED_KEY, Runtime};
use crate::bot::answer::{ImagePreparation, PreparedImage};
use crate::bot::media::{
    BatchBudget, ChunkFetcher, ContentTypeError, DownloadError, DownloadLimit, FetchError,
    ImageSource, MAX_IMAGE_BYTES, MediaError, MediaKind, MediaRef,
};
use crate::bot::types::MessageContext;
use crate::platform::digest::log_ref;
use crate::platform::workerbudget::REFERENCED_IMAGE_DOWNLOAD_BUDGET;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Url,
    IrisMedia,
}

impl SourceKind {
    pub const fn of(source: &ImageSource) -> Self {
        match source {
            ImageSource::Url(_) => Self::Url,
            ImageSource::Capability(_) => Self::IrisMedia,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::IrisMedia => "iris_media",
        }
    }
}

#[derive(Debug)]
pub enum Failure {
    Url(DownloadError<ContentTypeError>),
    Media(MediaError),
    FileUnsupported,
    TooLarge,
    Empty,
    Expired,
}

impl Failure {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Url(error) => url_reason(error),
            Self::Media(error) => media_reason(error),
            Self::FileUnsupported => "format",
            Self::TooLarge => "size",
            Self::Empty => "incomplete",
            Self::Expired => "timeout",
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => formatter.write_str("download image source URL"),
            Self::Media(_) => formatter.write_str("assemble image source"),
            Self::FileUnsupported => formatter.write_str("file analysis unsupported"),
            Self::TooLarge => formatter.write_str("referenced images exceed cumulative byte limit"),
            Self::Empty => formatter.write_str("image download returned no data"),
            Self::Expired => formatter.write_str("image download phase deadline exceeded"),
        }
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Url(error) => Some(error),
            Self::Media(error) => Some(error),
            Self::FileUnsupported | Self::TooLarge | Self::Empty | Self::Expired => None,
        }
    }
}

fn url_reason(error: &DownloadError<ContentTypeError>) -> &'static str {
    match error {
        DownloadError::Url(_) | DownloadError::Redirect => "invalid",
        DownloadError::TooLarge { .. } => "size",
        DownloadError::ContentType(_) => "format",
        DownloadError::Status(_) => "unknown",
        DownloadError::Request(_) | DownloadError::Body(_) if error.is_timeout() => "timeout",
        DownloadError::Request(_) | DownloadError::Body(_) => "transport",
    }
}

fn media_reason(error: &MediaError) -> &'static str {
    match error {
        MediaError::InvalidRef(_)
        | MediaError::InvalidChunkResponse
        | MediaError::Metadata
        | MediaError::BudgetMissing
        | MediaError::BudgetMismatch
        | MediaError::AlreadyConsumed => "invalid",
        MediaError::TooLarge => "size",
        MediaError::Integrity => "integrity",
        MediaError::Format => "format",
        MediaError::Incomplete => "incomplete",
        MediaError::Expired => "timeout",
        MediaError::Canceled => "canceled",
        MediaError::Fetch(source) => fetch_reason(source),
    }
}

fn fetch_reason(error: &FetchError) -> &'static str {
    let Some(error) = error.downcast_ref::<iris_client::Error>() else {
        return "unknown";
    };
    match error.http_error().map(iris_client::HttpError::status) {
        Some(400..=499) => "iris_4xx",
        Some(500..=599) => "iris_5xx",
        _ if error.is_transport() => "transport",
        _ => "unknown",
    }
}

#[derive(Debug)]
pub(super) struct Failed {
    pub(super) kind: SourceKind,
    pub(super) failure: Failure,
}

struct Batch<'c, R, F> {
    controller: &'c Controller<R, F>,
    budget: Option<BatchBudget>,
    deadline: Instant,
    total: usize,
}

impl<R: Runtime, F: ChunkFetcher + Send + Sync + 'static> Batch<'_, R, F> {
    async fn collect(mut self, sources: &Sources) -> Result<Vec<PreparedImage>, Failed> {
        let mut images = Vec::with_capacity(sources.as_slice().len());
        for source in sources.as_slice() {
            let image = self.fetch(source).await.map_err(|failure| Failed {
                kind: SourceKind::of(source),
                failure,
            })?;
            images.push(image);
        }
        Ok(images)
    }

    async fn fetch(&mut self, source: &ImageSource) -> Result<PreparedImage, Failure> {
        let remaining = MAX_IMAGE_BYTES.saturating_sub(self.total);
        if remaining == 0 {
            return Err(Failure::TooLarge);
        }
        let image = match source {
            ImageSource::Url(url) => self.url(url, remaining).await?,
            ImageSource::Capability(media_ref) => self.capability(media_ref, remaining).await?,
        };
        if image.data.is_empty() {
            return Err(Failure::Empty);
        }
        self.total += image.data.len();
        if self.total > MAX_IMAGE_BYTES {
            return Err(Failure::TooLarge);
        }
        Ok(image)
    }

    async fn url(&self, url: &str, remaining: usize) -> Result<PreparedImage, Failure> {
        let download = self
            .controller
            .runtime
            .download_image(url, DownloadLimit::new(remaining));
        let downloaded = timeout_at(self.deadline, download)
            .await
            .map_err(|_| Failure::Expired)?
            .map_err(Failure::Url)?;
        Ok(PreparedImage {
            data: downloaded.data.into(),
            mime_type: downloaded.mime_type,
        })
    }

    async fn capability(
        &self,
        media_ref: &MediaRef,
        remaining: usize,
    ) -> Result<PreparedImage, Failure> {
        let file = media_ref.kind() == MediaKind::File;
        let budget = self
            .budget
            .as_ref()
            .filter(|_| media_ref.kind() == MediaKind::MultiPhoto);
        let assemble = self
            .controller
            .parts
            .assembler
            .assemble(media_ref, budget, Some(remaining));
        let assembled = timeout_at(self.deadline, assemble)
            .await
            .map_err(|_| Failure::Expired)?;
        let media = match assembled {
            Err(MediaError::Format) if file => return Err(Failure::FileUnsupported),
            Err(error) => return Err(Failure::Media(error)),
            Ok(media) => media,
        };
        if file && media.validate_image().is_err() {
            return Err(Failure::FileUnsupported);
        }
        Ok(PreparedImage {
            data: media.data,
            mime_type: media.mime_type,
        })
    }
}

fn batch_budget(sources: &Sources) -> Result<Option<BatchBudget>, MediaError> {
    sources
        .as_slice()
        .iter()
        .filter_map(ImageSource::media_ref)
        .find(|media_ref| media_ref.kind() == MediaKind::MultiPhoto)
        .map(BatchBudget::new)
        .transpose()
}

impl<R: Runtime, F: ChunkFetcher + Send + Sync + 'static> Controller<R, F> {
    pub(super) async fn download(
        &self,
        sources: &Sources,
        deadline: Instant,
    ) -> Result<Vec<PreparedImage>, Failed> {
        let budget = batch_budget(sources).map_err(|error| Failed {
            kind: SourceKind::IrisMedia,
            failure: Failure::Media(error),
        })?;
        let batch = Batch {
            controller: self,
            budget,
            deadline: deadline.min(Instant::now() + REFERENCED_IMAGE_DOWNLOAD_BUDGET),
            total: 0,
        };
        batch.collect(sources).await
    }

    pub(super) async fn prepare(
        &self,
        context: &MessageContext,
        sources: &Sources,
        deadline: Instant,
    ) -> ImagePreparation {
        let user = log_ref(context.user_id.trim());
        tracing::debug!(room_ref = %log_ref(&context.room_id), user_id = %user, "image_download_attempt");
        match self.download(sources, deadline).await {
            Ok(images) => {
                let size_bytes: usize = images.iter().map(|image| image.data.len()).sum();
                tracing::debug!(
                    room_ref = %log_ref(&context.room_id),
                    user_id = %user,
                    image_count = images.len(),
                    size_bytes,
                    "image_download_success"
                );
                ImagePreparation::Ready(images)
            }
            Err(Failed {
                failure: Failure::FileUnsupported,
                ..
            }) => ImagePreparation::Notice(
                self.parts.messages.get(FILE_ANALYSIS_UNSUPPORTED_KEY, &[]),
            ),
            Err(Failed { kind, failure }) => {
                tracing::error!(
                    user_id = %user,
                    source_kind = kind.as_str(),
                    reason = failure.reason(),
                    "image_download_failed"
                );
                ImagePreparation::Notice(self.parts.messages.get(DOWNLOAD_FAILED.key, &[]))
            }
        }
    }
}
