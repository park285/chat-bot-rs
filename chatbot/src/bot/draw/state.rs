mod error;
mod keys;
pub mod migration;
mod record;
mod store;

use std::time::{Duration, SystemTime};

pub use error::StateError;
pub use keys::{has_reusable_scope, scope_keys};
pub use store::{StateStore, prune_expired};

#[cfg(test)]
mod tests;

use crate::bot::media::MAX_IMAGE_BYTES;
use crate::bot::types::ImageDownloadResult;

pub const STATE_TTL: Duration = Duration::from_hours(24);
const MAX_METADATA_BYTES: usize = 64 << 10;
const MAX_STORE_KEYS: usize = 2;
const MAX_USER_RECORDS: usize = 8;
const MAX_USER_ENCODED_BYTES: usize = 112 << 20;
const MAX_RECORDS: usize = 2000;
const MAX_TOTAL_ENCODED_BYTES: usize = 256 << 20;
const MAX_COORDINATION_FIELD_BYTES: usize = 1024;
const MAX_MIME_TYPE_BYTES: usize = 128;
const MAX_FUTURE_SKEW: Duration = Duration::from_mins(2);
const MAX_PROMPT_CHARS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageState {
    pub prompt: String,
    pub image: ImageDownloadResult,
    pub edit_count: u32,
    pub stored_at: SystemTime,
}

pub fn truncate_prompt(prompt: &str) -> String {
    match prompt.char_indices().nth(MAX_PROMPT_CHARS) {
        Some((end, _)) => prompt[..end].trim().to_owned(),
        None => prompt.trim().to_owned(),
    }
}

pub const fn check_image_size(bytes: usize) -> Result<(), StateError> {
    limit("image bytes", bytes, MAX_IMAGE_BYTES)
}

const fn limit(kind: &'static str, actual: usize, max: usize) -> Result<(), StateError> {
    if actual > max {
        return Err(StateError::Limit {
            kind,
            actual,
            limit: max,
        });
    }
    Ok(())
}

fn check_image(image: &ImageDownloadResult) -> Result<(), StateError> {
    if image.data.is_empty() {
        return Err(StateError::Invalid("image data is empty"));
    }
    check_image_size(image.data.len())?;
    limit(
        "MIME type bytes",
        image.mime_type.trim().len(),
        MAX_MIME_TYPE_BYTES,
    )
}
