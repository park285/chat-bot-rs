mod error;
mod keys;
pub mod record;

use std::time::Duration;

use chatbot_platform::mediatype::MAX_IMAGE_BYTES;

pub use error::StateError;
pub use keys::{Scope, check_coordinates, scope_keys};

const MAX_METADATA_BYTES: usize = 64 << 10;
const MAX_COORDINATION_FIELD_BYTES: usize = 1024;
const MAX_MIME_TYPE_BYTES: usize = 128;
const MAX_FUTURE_SKEW: Duration = Duration::from_mins(2);
const MAX_PROMPT_CHARS: usize = 4000;

pub fn truncate_prompt(prompt: &str) -> String {
    match prompt.char_indices().nth(MAX_PROMPT_CHARS) {
        Some((end, _)) => prompt[..end].trim().to_owned(),
        None => prompt.trim().to_owned(),
    }
}

pub const fn check_image_size(bytes: usize) -> Result<(), StateError> {
    limit("image bytes", bytes, MAX_IMAGE_BYTES)
}

pub const fn limit(kind: &'static str, actual: usize, max: usize) -> Result<(), StateError> {
    if actual > max {
        return Err(StateError::Limit {
            kind,
            actual,
            limit: max,
        });
    }
    Ok(())
}

pub fn check_image(image_size: usize, mime_type: &str) -> Result<(), StateError> {
    if image_size == 0 {
        return Err(StateError::Invalid("image data is empty"));
    }
    check_image_size(image_size)?;
    limit(
        "MIME type bytes",
        mime_type.trim().len(),
        MAX_MIME_TYPE_BYTES,
    )
}
