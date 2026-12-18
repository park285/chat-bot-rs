use iris_client::MediaChunkRequest;
use iris_client::webhook::{MESSAGE_TYPE_FILE, MESSAGE_TYPE_MULTI_PHOTO, MESSAGE_TYPE_PHOTO};
use serde::Serialize;
use thiserror::Error;

use super::json::{self, Members};
use super::{MAX_CHUNK_BYTES, MAX_MEDIA_COUNT, MEDIA_REF_VERSION};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Photo,
    MultiPhoto,
    File,
}

impl MediaKind {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Photo => MESSAGE_TYPE_PHOTO,
            Self::MultiPhoto => MESSAGE_TYPE_MULTI_PHOTO,
            Self::File => MESSAGE_TYPE_FILE,
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [Self::Photo, Self::MultiPhoto, Self::File]
            .into_iter()
            .find(|kind| kind.code() == code)
    }

    pub const fn is_single(self) -> bool {
        !matches!(self, Self::MultiPhoto)
    }

    pub const fn iris_kind(self) -> iris_client::MediaKind {
        match self {
            Self::Photo => iris_client::MediaKind::Image,
            Self::MultiPhoto => iris_client::MediaKind::MultiImage,
            Self::File => iris_client::MediaKind::File,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum InvalidMediaRef {
    #[error("invalid media ref: ref JSON is invalid")]
    Json,
    #[error("invalid media ref: ref JSON is missing identity")]
    MissingIdentity,
    #[error("invalid media ref: unsupported version")]
    Version,
    #[error("invalid media ref: source identity is incomplete")]
    Identity,
    #[error("invalid media ref: media index/count is invalid")]
    IndexCount,
    #[error("invalid media ref: single media type requires index 0 and count 1")]
    SingleMedia,
    #[error("invalid media ref: unsupported message type")]
    Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRefParts {
    pub version: i64,
    pub message_id: String,
    pub source_generation_id: i64,
    pub raw_source_log_id: i64,
    pub source_log_id: i64,
    pub chat_id: String,
    pub chat_log_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub media_index: i64,
    pub media_count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(into = "MediaRefParts")]
pub struct MediaRef {
    message_id: String,
    source_generation_id: i64,
    raw_source_log_id: i64,
    source_log_id: i64,
    chat_id: String,
    chat_log_id: String,
    kind: MediaKind,
    media_index: usize,
    media_count: usize,
}

fn well_typed(name: &str, raw: &str) -> bool {
    let decodes = match name {
        "messageId" | "chatId" | "chatLogId" | "type" => json::decode_string(raw).is_some(),
        "version" | "sourceGenerationId" | "rawSourceLogId" | "sourceLogId" | "mediaIndex"
        | "mediaCount" => json::decode_integer(raw).is_some(),
        _ => return false,
    };
    decodes || raw == "null"
}

fn required<T>(
    members: &Members<'_>,
    key: &str,
    decode: impl Fn(&str) -> Option<T>,
) -> Result<T, InvalidMediaRef> {
    json::member(members, key)
        .filter(|raw| *raw != "null")
        .and_then(decode)
        .ok_or(InvalidMediaRef::MissingIdentity)
}

impl MediaRefParts {
    pub fn parse(text: &str) -> Result<Self, InvalidMediaRef> {
        let members = json::object_members(text).map_err(|_| InvalidMediaRef::Json)?;
        if !members.iter().all(|(name, raw)| well_typed(name, raw)) {
            return Err(InvalidMediaRef::Json);
        }
        let integer = |key| required(&members, key, json::decode_integer);
        let string = |key| required(&members, key, json::decode_string);
        Ok(Self {
            version: integer("version")?,
            message_id: string("messageId")?,
            source_generation_id: integer("sourceGenerationId")?,
            raw_source_log_id: integer("rawSourceLogId")?,
            source_log_id: integer("sourceLogId")?,
            chat_id: string("chatId")?,
            chat_log_id: string("chatLogId")?,
            kind: string("type")?,
            media_index: integer("mediaIndex")?,
            media_count: integer("mediaCount")?,
        })
    }
}

pub fn canonical_positive_decimal(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<i64>().is_ok_and(|parsed| parsed > 0)
}

fn identity_complete(parts: &MediaRefParts) -> bool {
    !parts.message_id.trim().is_empty()
        && parts.source_generation_id >= 0
        && parts.raw_source_log_id > 0
        && parts.source_log_id > 0
        && canonical_positive_decimal(&parts.chat_id)
        && canonical_positive_decimal(&parts.chat_log_id)
}

fn index_and_count(parts: &MediaRefParts) -> Result<(usize, usize), InvalidMediaRef> {
    let count = usize::try_from(parts.media_count)
        .ok()
        .filter(|count| (1..=MAX_MEDIA_COUNT).contains(count));
    let index = usize::try_from(parts.media_index).ok();
    match (index, count) {
        (Some(index), Some(count)) if index < count => Ok((index, count)),
        _ => Err(InvalidMediaRef::IndexCount),
    }
}

impl MediaRef {
    pub fn new(parts: MediaRefParts) -> Result<Self, InvalidMediaRef> {
        if parts.version != MEDIA_REF_VERSION {
            return Err(InvalidMediaRef::Version);
        }
        if !identity_complete(&parts) {
            return Err(InvalidMediaRef::Identity);
        }
        let (media_index, media_count) = index_and_count(&parts)?;
        let kind = MediaKind::from_code(&parts.kind).ok_or(InvalidMediaRef::Kind)?;
        if kind.is_single() && (media_index != 0 || media_count != 1) {
            return Err(InvalidMediaRef::SingleMedia);
        }
        Ok(Self {
            message_id: parts.message_id,
            source_generation_id: parts.source_generation_id,
            raw_source_log_id: parts.raw_source_log_id,
            source_log_id: parts.source_log_id,
            chat_id: parts.chat_id,
            chat_log_id: parts.chat_log_id,
            kind,
            media_index,
            media_count,
        })
    }

    pub fn parse(text: &str) -> Result<Self, InvalidMediaRef> {
        Self::new(MediaRefParts::parse(text)?)
    }

    pub fn parts(&self) -> MediaRefParts {
        MediaRefParts::from(self.clone())
    }

    pub fn message_id(&self) -> &str {
        &self.message_id
    }

    pub const fn source_generation_id(&self) -> i64 {
        self.source_generation_id
    }

    pub const fn raw_source_log_id(&self) -> i64 {
        self.raw_source_log_id
    }

    pub const fn source_log_id(&self) -> i64 {
        self.source_log_id
    }

    pub fn chat_id(&self) -> &str {
        &self.chat_id
    }

    pub fn chat_log_id(&self) -> &str {
        &self.chat_log_id
    }

    pub const fn kind(&self) -> MediaKind {
        self.kind
    }

    pub const fn media_index(&self) -> usize {
        self.media_index
    }

    pub const fn media_count(&self) -> usize {
        self.media_count
    }

    pub fn same_batch(&self, other: &Self) -> bool {
        Self {
            media_index: self.media_index,
            ..other.clone()
        } == *self
    }

    pub fn chunk_request(&self, offset: i64) -> MediaChunkRequest {
        MediaChunkRequest::builder()
            .message_id(self.message_id.trim())
            .source_generation_id(self.source_generation_id)
            .raw_source_log_id(self.raw_source_log_id)
            .source_log_id(self.source_log_id)
            .chat_id(&self.chat_id)
            .chat_log_id(&self.chat_log_id)
            .kind(self.kind.iris_kind())
            .media_index(i64::try_from(self.media_index).unwrap_or(i64::MAX))
            .offset(offset)
            .length(i64::try_from(MAX_CHUNK_BYTES).unwrap_or(i64::MAX))
            .build()
            .expect("validated MediaRef produces a valid MediaChunkRequest")
    }
}

impl From<MediaRef> for MediaRefParts {
    fn from(media_ref: MediaRef) -> Self {
        Self {
            version: MEDIA_REF_VERSION,
            message_id: media_ref.message_id,
            source_generation_id: media_ref.source_generation_id,
            raw_source_log_id: media_ref.raw_source_log_id,
            source_log_id: media_ref.source_log_id,
            chat_id: media_ref.chat_id,
            chat_log_id: media_ref.chat_log_id,
            kind: media_ref.kind.code().to_owned(),
            media_index: i64::try_from(media_ref.media_index).unwrap_or(i64::MAX),
            media_count: i64::try_from(media_ref.media_count).unwrap_or(i64::MAX),
        }
    }
}
