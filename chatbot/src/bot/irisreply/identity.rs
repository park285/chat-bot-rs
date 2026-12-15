use aws_lc_rs::digest::{Context, Digest, SHA256};
use tokio_util::bytes::Bytes;

use crate::bot::artifact::Prepared;
use crate::bot::types::{ImageReplyCommand, ReplyAddress, ReplyTarget};
use crate::platform::digest::{hex, sha256_hex};

pub use crate::platform::irisrequest::client_request_id_for_canonical;

const TRUNCATED_HASH_LEN: usize = 32;
const ARTIFACT_DIGEST_BYTES: usize = 8;

fn digest_of(parts: &[&[u8]]) -> Digest {
    let mut context = Context::new(&SHA256);
    for part in parts {
        context.update(part);
    }
    context.finish()
}

pub fn truncated_hash(value: &str) -> String {
    let mut digest = sha256_hex(value.as_bytes());
    digest.truncate(TRUNCATED_HASH_LEN);
    digest
}

pub fn truncated_log_hash(value: &str) -> Option<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then(|| truncated_hash(&normalized))
}

fn canonical_message_id(meta: ReplyTarget<'_>) -> Option<&str> {
    Some(meta.canonical_message_id.trim()).filter(|id| !id.is_empty())
}

pub fn content_reply_identity(meta: &impl ReplyAddress) -> Option<String> {
    canonical_message_id(meta.reply_target()).map(|id| format!("canonical\x1f{id}"))
}

pub fn client_request_id(meta: &impl ReplyAddress, phase: &str, ordinal: usize) -> Option<String> {
    client_request_id_for_canonical(meta.reply_target().canonical_message_id, phase, ordinal)
}

pub fn answer_client_request_id(meta: &impl ReplyAddress) -> Option<String> {
    client_request_id(meta, "answer", 0)
}

pub fn artifact_client_request_id(meta: &impl ReplyAddress, prepared: &Prepared) -> Option<String> {
    let seed = content_reply_identity(meta)?;
    let digest = digest_of(&[
        prepared.format().as_str().as_bytes(),
        &[0],
        prepared.file_name().as_bytes(),
        &[0],
        prepared.content(),
    ]);
    Some(format!(
        "chatbotrs:{}:artifact:{}",
        truncated_log_hash(&seed).unwrap_or_default(),
        hex(&digest.as_ref()[..ARTIFACT_DIGEST_BYTES])
    ))
}

pub fn draw_image_client_request_id(meta: &impl ReplyAddress, payload: &str) -> Option<String> {
    canonical_message_id(meta.reply_target()).map(|seed| {
        format!(
            "chatbotrs:{}:image:{}",
            truncated_hash(seed),
            truncated_hash(payload)
        )
    })
}

pub fn image_client_request_id(meta: &impl ReplyAddress, image_data: &[u8]) -> Option<String> {
    content_reply_identity(meta).map(|seed| {
        format!(
            "chatbotrs:{}:image:{}",
            truncated_log_hash(&seed).unwrap_or_default(),
            truncated_hash(&sha256_hex(image_data))
        )
    })
}

pub fn image_reply_command(
    meta: &impl ReplyAddress,
    image_data: Bytes,
    mime_type: String,
) -> ImageReplyCommand {
    let meta = meta.reply_target();
    ImageReplyCommand {
        room_id: meta.room_id.to_owned(),
        client_request_id: image_client_request_id(&meta, &image_data).unwrap_or_default(),
        thread_id: meta.thread_id.to_owned(),
        image_data,
        mime_type,
    }
}

pub fn batch_client_request_id(commands: &[ImageReplyCommand]) -> Option<String> {
    let ids: Option<Vec<&str>> = commands
        .iter()
        .map(|command| Some(command.client_request_id.trim()).filter(|id| !id.is_empty()))
        .collect();
    ids.filter(|ids| !ids.is_empty())
        .map(|ids| format!("batch-{}", sha256_hex(ids.join("\n").as_bytes())))
}
