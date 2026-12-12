use thiserror::Error;

use crate::bot::answer::Turn;
use crate::bot::chatstats::{self, Failure};
use crate::bot::draw;
use crate::bot::irisreply::ReplyTransport;
use crate::bot::media::{
    BatchBudget, DownloadLimit, ImageSource, InvalidImageSource, MAX_IMAGE_BYTES, MediaError,
    MediaKind, MediaRef, validate_image_source_set,
};
use crate::bot::profile::MediaDownloader;
use crate::bot::service::paidwork::{Limiter, Refusal};
use crate::bot::service::queuefull::Notice;
use crate::bot::service::reply::Replies;
use crate::bot::service::scope::Attribution;
use crate::bot::types::{
    ChildJob, ExecutionLane, ImageDownloadResult, JobRuntime, MessageContext, PaidWork,
};
use crate::inbox::{Outcome, Processing};
use crate::platform::promptguard::CheckError;
use crate::session::Session;

use super::super::core::Handle;
use super::super::ports::Ports;
use super::GENERATION_FAILED_KEY;

pub const fn refusal_outcome(refusal: Refusal) -> Option<Outcome> {
    match refusal {
        Refusal::Contention { notified: true } => None,
        Refusal::Contention { notified: false } | Refusal::Invariant => Some(Outcome::Failed),
    }
}

impl<P: Ports> JobRuntime for Handle<P> {
    async fn acquire_paid_work(
        &self,
        meta: &MessageContext,
        lane: ExecutionLane,
    ) -> Option<PaidWork> {
        admit_reported(&self.paid, &self.replies, meta, lane).await
    }

    async fn enqueue(&self, processing: &Processing, meta: &MessageContext, job: ChildJob) -> bool {
        self.pools
            .for_kind(job.kind)
            .submit(processing, meta, job)
            .await
    }
}

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("download image")]
    Download(#[source] <crate::bot::media::ImageDownloader as MediaDownloader>::Error),
    #[error("validate draw image source")]
    Source(#[source] InvalidImageSource),
    #[error("assemble draw image source")]
    Media(#[source] MediaError),
}

impl<P: Ports> Handle<P> {
    pub async fn assemble_draw_source(
        &self,
        media_ref: &MediaRef,
    ) -> Result<ImageDownloadResult, MediaError> {
        let media = match media_ref.kind() {
            MediaKind::File => {
                let media = self
                    .assembler
                    .assemble(media_ref, None, Some(MAX_IMAGE_BYTES))
                    .await?;
                media.validate_image()?;
                media
            }
            MediaKind::MultiPhoto => {
                let budget = BatchBudget::new(media_ref)?;
                self.assembler
                    .assemble(media_ref, Some(&budget), None)
                    .await?
            }
            MediaKind::Photo => self.assembler.assemble(media_ref, None, None).await?,
        };
        Ok(ImageDownloadResult {
            data: media.data.into(),
            mime_type: media.mime_type,
        })
    }
}

impl<P: Ports> draw::Runtime for Handle<P> {
    type LoadError = LoadError;
    type SessionError = crate::session::StoreError;

    async fn resolve_session(&self, context: &MessageContext) -> Option<MessageContext> {
        self.resolve_active_session(context).await
    }

    async fn guard_failure(&self, context: &MessageContext, error: &CheckError) {
        self.escalation
            .handle_guard_failure(&self.replies, context, error)
            .await;
    }

    async fn session(&self, session_id: &str) -> Result<Option<Session>, Self::SessionError> {
        self.load_session(session_id).await.map(Some)
    }

    async fn load_image(
        &self,
        _context: &MessageContext,
        source: &ImageSource,
    ) -> Result<ImageDownloadResult, LoadError> {
        validate_image_source_set(std::slice::from_ref(source)).map_err(LoadError::Source)?;
        match source {
            ImageSource::Url(url) => self
                .media
                .download_image(url, DownloadLimit::DEFAULT)
                .await
                .map_err(LoadError::Download),
            ImageSource::Capability(media_ref) => self
                .assemble_draw_source(media_ref)
                .await
                .map_err(LoadError::Media),
        }
    }

    async fn send_mention(&self, context: &MessageContext) {
        self.send_sender_mention(context, "send_draw_mention_failed")
            .await;
    }

    async fn finalize_answer(&self, context: &MessageContext, prompt: &str, answer: &str) -> bool {
        let Some(controller) = self.answer_controller() else {
            return false;
        };
        let turn = Turn {
            prompt,
            answer,
            usage: crate::ai::TokenUsage::default(),
            model: "",
            persona: None,
        };
        controller.finalize(context, turn).await
    }

    async fn notify_queue_full(
        &self,
        context: &MessageContext,
        message_key: &'static str,
        failure_log: &'static str,
    ) {
        let notice = Notice {
            message_key,
            failure_log,
        };
        self.notices.notify(&self.replies, context, notice).await;
    }
}

impl<P: Ports> chatstats::Runtime for Handle<P> {
    async fn chat_analytics_failed(&self, meta: &MessageContext, failure: &Failure) {
        tracing::warn!(error = failure as &(dyn std::error::Error + 'static), room = %meta.room_id, "chat_analytics_failed");
        self.replies
            .send_message(
                meta,
                GENERATION_FAILED_KEY,
                "send_chat_analytics_error_failed",
            )
            .await;
    }
}

pub async fn admit_reported<T: ReplyTransport>(
    limiter: &Limiter,
    replies: &Replies<T>,
    meta: &MessageContext,
    lane: ExecutionLane,
) -> Option<PaidWork> {
    match limiter.admit(replies, meta, lane).await {
        Ok(paid_work) => Some(paid_work),
        Err(refusal) => {
            if let Some(outcome) = refusal_outcome(refusal) {
                Attribution::report(outcome);
            }
            None
        }
    }
}
