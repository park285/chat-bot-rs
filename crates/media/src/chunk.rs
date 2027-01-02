use chatbot_platform::mediatype::MAX_IMAGE_BYTES;
use iris_client::{MediaChunkRequest, MediaChunkResponse};

use super::error::MediaError;
use super::limits::MAX_FILE_BYTES;
use super::media_ref::{MediaKind, MediaRef};

const MAX_MIME_BYTES: usize = 128;
const SHA256_HEX_LEN: usize = 64;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_total: i64,
    pub image: bool,
}

impl Limits {
    pub fn new(kind: MediaKind, byte_limit: Option<usize>) -> Self {
        let (default, image) = if kind == MediaKind::File {
            (MAX_FILE_BYTES, false)
        } else {
            (MAX_IMAGE_BYTES, true)
        };
        let max = byte_limit
            .filter(|limit| *limit > 0 && *limit < default)
            .unwrap_or(default);
        Self {
            max_total: i64::try_from(max).unwrap_or(i64::MAX),
            image,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkMetadata {
    pub total: i64,
    pub mime_type: String,
    pub sha256: String,
}

pub struct ValidatedChunk {
    pub data: tokio_util::bytes::Bytes,
    pub metadata: ChunkMetadata,
    pub eof: bool,
}

pub fn validate_chunk_response(
    response: MediaChunkResponse,
    media_ref: &MediaRef,
    request: &MediaChunkRequest,
    limits: Limits,
) -> Result<ValidatedChunk, MediaError> {
    validate_metadata(&response, media_ref, limits)?;
    if response.chunk.is_empty() {
        return Err(MediaError::InvalidChunkResponse);
    }
    let length = i64::try_from(response.chunk.len()).map_err(|_| MediaError::TooLarge)?;
    if length > request.length() {
        return Err(MediaError::TooLarge);
    }
    let end = request
        .offset()
        .checked_add(length)
        .ok_or(MediaError::Incomplete)?;
    if request.offset() < 0
        || end > response.total_length
        || response.eof != (end == response.total_length)
        || (!response.eof && length != request.length())
    {
        return Err(MediaError::Incomplete);
    }
    Ok(ValidatedChunk {
        data: response.chunk,
        metadata: ChunkMetadata {
            total: response.total_length,
            mime_type: response.mime_type,
            sha256: response.sha256,
        },
        eof: response.eof,
    })
}

fn validate_metadata(
    response: &MediaChunkResponse,
    media_ref: &MediaRef,
    limits: Limits,
) -> Result<(), MediaError> {
    if response.total_length <= 0 || response.total_length > limits.max_total {
        return Err(MediaError::TooLarge);
    }
    let expected_count = i64::try_from(media_ref.media_count()).unwrap_or(i64::MAX);
    if response.media_count < 1 || response.media_count != expected_count {
        return Err(MediaError::Metadata);
    }
    normalize_mime(&response.mime_type)
        .filter(|mime| !limits.image || supported_image_mime(mime))
        .ok_or(MediaError::Format)?;
    if !is_lower_sha256_hex(&response.sha256) {
        return Err(MediaError::Integrity);
    }
    Ok(())
}

fn is_mime_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
                )
        })
}

pub fn normalize_mime(value: &str) -> Option<&str> {
    if value.is_empty() || value.len() > MAX_MIME_BYTES || !value.is_ascii() {
        return None;
    }
    let mut parts = value.split('/');
    let valid = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(major), Some(minor), None) if is_mime_token(major) && is_mime_token(minor)
    );
    valid.then_some(value)
}

fn is_lower_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn supported_image_mime(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "image/jpeg" | "image/png" | "image/webp" | "image/gif"
    )
}

pub fn valid_image_magic(mime_type: &str, data: &[u8]) -> bool {
    match mime_type.to_ascii_lowercase().as_str() {
        "image/jpeg" => data.starts_with(&[0xff, 0xd8, 0xff]),
        "image/png" => data.starts_with(&PNG_MAGIC),
        "image/gif" => data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a"),
        "image/webp" => data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP",
        _ => false,
    }
}
