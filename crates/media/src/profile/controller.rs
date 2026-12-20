use std::fmt;
use std::future::Future;
use std::sync::Arc;

use chatbot_session::messages::Catalog;

use super::log_ref;
use super::lookup::{Lookup, LookupError};
use super::media::{MediaDownloader, PROFILE_MEDIA_LIMIT, PROFILE_MEDIA_TIMEOUT};
use super::roster::Roster;
use chatbot_features::irisreply::image_reply_command;
use chatbot_features::mentions::targets_with_prompt_names;
use chatbot_features::types::{
    ImageDownloadResult, ImageReplyCommand, IncomingMentionTarget, MessageContext, PolicyReplier,
    ReplyPolicy,
};

pub trait Runtime: PolicyReplier + MediaDownloader {
    fn send_profile_image(
        &self,
        meta: &MessageContext,
        command: ImageReplyCommand,
    ) -> impl Future<Output = chatbot_inbox::Outcome> + Send;
}

pub struct Controller<R, L> {
    pub(super) runtime: R,
    pub(super) lookup: Option<L>,
    pub(super) roster: Arc<Roster>,
    pub(super) catalog: Arc<Catalog>,
}

#[derive(Debug)]
enum MediaFailure<E> {
    MissingUrl,
    Download(E),
    TimedOut,
    TooLarge(usize),
}

impl<E: std::error::Error + 'static> fmt::Display for MediaFailure<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingUrl => {
                formatter.write_str("download profile image: profile image not found")
            }
            Self::Download(_) => formatter.write_str("download profile image"),
            Self::TimedOut => write!(
                formatter,
                "download profile image: no response within {}s",
                PROFILE_MEDIA_TIMEOUT.as_secs()
            ),
            Self::TooLarge(bytes) => write!(
                formatter,
                "download profile image: {bytes} bytes exceed {}",
                PROFILE_MEDIA_LIMIT.bytes()
            ),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for MediaFailure<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Download(source) => Some(source),
            Self::MissingUrl | Self::TimedOut | Self::TooLarge(_) => None,
        }
    }
}

pub(super) const fn policy(failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy {
        request_phase: "",
        failure_log,
        on_success: None,
        on_failure: None,
    }
}

pub(super) fn mention_targets(meta: &MessageContext, prompt: &str) -> Vec<IncomingMentionTarget> {
    targets_with_prompt_names(prompt, &meta.mentions)
}

impl<R: Runtime, L: Lookup> Controller<R, L> {
    pub const fn new(
        runtime: R,
        lookup: Option<L>,
        roster: Arc<Roster>,
        catalog: Arc<Catalog>,
    ) -> Self {
        Self {
            runtime,
            lookup,
            roster,
            catalog,
        }
    }

    pub(super) async fn reply_key(
        &self,
        meta: &MessageContext,
        key: &str,
        failure_log: &'static str,
    ) -> bool {
        let message = self.catalog.get_in(&meta.room_id, key, &[]);
        self.runtime
            .send_reply_with_policy(meta, &message, policy(failure_log))
            .await
    }

    pub async fn profile_usage(&self, meta: &MessageContext) {
        self.reply_key(
            meta,
            "bot.profile.usage",
            "send_profile_usage_message_failed",
        )
        .await;
    }

    pub async fn profile(&self, meta: &MessageContext, prompt: &str) {
        let targets = mention_targets(meta, prompt);
        let Some(target) = targets.first() else {
            return self.profile_usage(meta).await;
        };
        let Some(lookup) = self.lookup.as_ref() else {
            self.reply_key(
                meta,
                "bot.profile.unavailable",
                "send_profile_unavailable_message_failed",
            )
            .await;
            return;
        };
        match lookup
            .profile_image(&meta.room_id, target.user_id.trim())
            .await
        {
            Ok(url) => self.send_profile_image(meta, &url).await,
            Err(error) => self.profile_lookup_failed(meta, &error).await,
        }
    }

    async fn download(
        &self,
        url: &str,
    ) -> Result<ImageDownloadResult, MediaFailure<<R as MediaDownloader>::Error>> {
        let url = url.trim();
        if url.is_empty() {
            return Err(MediaFailure::MissingUrl);
        }
        let downloaded = tokio::time::timeout(
            PROFILE_MEDIA_TIMEOUT,
            self.runtime.download_profile_media(url),
        )
        .await
        .map_err(|_| MediaFailure::TimedOut)?
        .map_err(MediaFailure::Download)?;
        if downloaded.data.len() > PROFILE_MEDIA_LIMIT.bytes() {
            return Err(MediaFailure::TooLarge(downloaded.data.len()));
        }
        Ok(downloaded)
    }

    async fn fetch_profile_image(
        &self,
        meta: &MessageContext,
        url: &str,
    ) -> Option<ImageDownloadResult> {
        let requester = log_ref(&meta.user_id);
        tracing::info!(room = %meta.room_id, user_id = %requester, chat_log_id = %meta.chat_log_id, "profile_image_download_attempt");
        match self.download(url).await {
            Ok(downloaded) => {
                tracing::info!(room = %meta.room_id, user_id = %requester, chat_log_id = %meta.chat_log_id, size_bytes = downloaded.data.len(), mime_type = %downloaded.mime_type, "profile_image_download_success");
                Some(downloaded)
            }
            Err(error) => {
                tracing::warn!(room = %meta.room_id, user_id = %requester, chat_log_id = %meta.chat_log_id, error = &error as &(dyn std::error::Error + 'static), "profile_image_download_failed");
                None
            }
        }
    }

    async fn send_profile_image(&self, meta: &MessageContext, url: &str) {
        let Some(downloaded) = self.fetch_profile_image(meta, url).await else {
            self.reply_key(
                meta,
                "bot.profile.download_failed",
                "send_profile_image_download_failure_message_failed",
            )
            .await;
            return;
        };
        let command = image_reply_command(meta, downloaded.data, downloaded.mime_type);
        if self.runtime.send_profile_image(meta, command).await == chatbot_inbox::Outcome::Permanent
        {
            self.reply_key(
                meta,
                "bot.profile.image_send_failed",
                "send_profile_image_send_failure_message_failed",
            )
            .await;
        }
    }

    async fn profile_lookup_failed(&self, meta: &MessageContext, error: &LookupError) {
        tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), chat_log_id = %meta.chat_log_id, error = error as &(dyn std::error::Error + 'static), "profile_lookup_failed");
        let (key, failure_log) = match error {
            LookupError::ImageNotFound => (
                "bot.profile.not_found",
                "send_profile_not_found_message_failed",
            ),
            _ => (
                "bot.profile.lookup_failed",
                "send_profile_lookup_failure_message_failed",
            ),
        };
        self.reply_key(meta, key, failure_log).await;
    }
}
