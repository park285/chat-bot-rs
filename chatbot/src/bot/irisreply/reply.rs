use iris_client::{
    ImageOptions, MediaContentType, MentionUserId, ReplyMention, ReplyMeta, TextOptions,
};
use thiserror::Error;

use crate::bot::types::{MarkdownReplyCommand, MentionTarget, ReplyCommand};
use crate::platform::plaintext::render_plain_after_mention;

pub const MAX_MARKDOWN_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("markdown reply is {} bytes; the limit is {}", self.bytes, MAX_MARKDOWN_BYTES)]
pub struct MarkdownTooLarge {
    pub bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextReply {
    room_id: String,
    body: String,
    rich_text: bool,
    options: TextOptions,
}

impl TextReply {
    pub fn plain(command: &ReplyCommand) -> Self {
        Self {
            room_id: command.room_id.clone(),
            body: command.message.clone(),
            rich_text: false,
            options: reply_options(
                &command.thread_id,
                &command.client_request_id,
                command.mention.as_ref(),
            ),
        }
    }

    pub fn render_markdown(command: &MarkdownReplyCommand) -> Result<Self, MarkdownTooLarge> {
        let bytes = command.markdown.len();
        if command.plaintext && bytes > MAX_MARKDOWN_BYTES {
            return Err(MarkdownTooLarge { bytes });
        }
        let body = match (&command.mention, command.plaintext) {
            (Some(mention), true) => {
                render_plain_after_mention(&command.markdown, &mention.nickname)
            }
            (None, true) => kakaoformat::render(&command.markdown),
            (Some(mention), false) => literal_leading_mention(&command.markdown, &mention.nickname),
            (None, false) => command.markdown.clone(),
        };
        Ok(Self {
            room_id: command.room_id.clone(),
            body,
            rich_text: !command.plaintext,
            options: reply_options(
                &command.thread_id,
                &command.client_request_id,
                command.mention.as_ref(),
            ),
        })
    }

    pub fn room_id(&self) -> &str {
        &self.room_id
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub const fn rich_text(&self) -> bool {
        self.rich_text
    }

    pub const fn options(&self) -> &TextOptions {
        &self.options
    }
}

fn non_empty(value: &str) -> Option<String> {
    Some(value.trim())
        .filter(|trimmed| !trimmed.is_empty())
        .map(str::to_owned)
}

pub(super) fn valid_reply_thread_id(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<i64>().is_ok()
}

pub(super) fn reply_options(
    thread_id: &str,
    client_request_id: &str,
    mention: Option<&MentionTarget>,
) -> TextOptions {
    let mut meta = ReplyMeta::new();
    if let Some(id) = non_empty(client_request_id) {
        meta = meta.with_client_request_id(id);
    }
    if let Some(thread) = Some(thread_id.trim()).filter(|thread| valid_reply_thread_id(thread)) {
        meta = meta.with_thread_id(thread);
    }
    let mentions = mention
        .and_then(|mention| {
            ReplyMention::by_nickname(
                MentionUserId::Number(mention.user_id),
                mention.nickname.trim(),
            )
            .ok()
        })
        .into_iter()
        .collect();
    TextOptions::new().with_meta(meta).with_mentions(mentions)
}

pub(super) fn image_options(
    thread_id: &str,
    client_request_id: &str,
    mime_type: &str,
) -> Result<ImageOptions, iris_client::Error> {
    let mut meta = ReplyMeta::new();
    if let Some(id) = non_empty(client_request_id) {
        meta = meta.with_client_request_id(id);
    }
    if let Some(thread) = non_empty(thread_id) {
        meta = meta.with_thread_id(thread);
    }
    let mut options = ImageOptions::new().with_meta(meta);
    if let Some(mime_type) = non_empty(mime_type) {
        options = options.with_content_type(MediaContentType::parse(&mime_type)?);
    }
    Ok(options)
}

pub(super) fn file_meta(thread_id: &str, client_request_id: &str) -> ReplyMeta {
    reply_options(thread_id, client_request_id, None).meta
}

pub(super) fn literal_leading_mention(markdown: &str, nickname: &str) -> String {
    let prefix = format!("@{}\n\n", nickname.trim());
    let Some(body) = markdown.strip_prefix(prefix.as_str()) else {
        return markdown.to_owned();
    };
    let mut literal = String::with_capacity(markdown.len() + prefix.len());
    for character in prefix.chars() {
        if character.is_ascii_punctuation() {
            literal.push('\\');
        }
        literal.push(character);
    }
    literal.push_str(body);
    literal
}
