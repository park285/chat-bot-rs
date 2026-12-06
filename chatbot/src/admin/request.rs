use http::HeaderMap;
use http::header::CONTENT_TYPE;
use serde::Deserialize;

use crate::platform::jsonstrict::{self, JsonObject};
use crate::platform::mediatype::parse_media_type;

pub const MAX_BODY_BYTES: usize = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BodyError {
    TooLarge,
    UnsupportedMediaType,
    Invalid,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct ResetBody {
    #[serde(rename = "roomId")]
    pub room: Option<String>,
    #[serde(rename = "threadId")]
    pub thread: Option<String>,
    #[serde(rename = "userId")]
    pub user: Option<String>,
}

pub(super) fn decode_reset(headers: &HeaderMap, body: &[u8]) -> Result<ResetBody, BodyError> {
    if let Some(content_type) = headers.get(CONTENT_TYPE) {
        let declared = std::str::from_utf8(content_type.as_bytes())
            .map(str::trim)
            .map_err(|_| BodyError::UnsupportedMediaType)?;
        if !declared.is_empty()
            && parse_media_type(declared).ok().as_deref() != Some("application/json")
        {
            return Err(BodyError::UnsupportedMediaType);
        }
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(BodyError::TooLarge);
    }
    jsonstrict::from_slice::<Option<JsonObject<ResetBody>>>(body)
        .map(|body| body.map_or_default(|JsonObject(body)| body))
        .map_err(|_| BodyError::Invalid)
}
