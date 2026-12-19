use thiserror::Error;

use super::json::{self, Members, member};
use super::media_ref::{MediaKind, MediaRef, MediaRefParts, canonical_positive_decimal};
use super::source::ImageSource;
use super::{MAX_MEDIA_COUNT, MEDIA_REF_VERSION};
use chatbot_features::types::IncomingMessage;

const DIRECT_KEY: &str = "media";
const REFERENCED_KEY: &str = "src_media";
const SELECTOR_KEY: &str = "srcLogId";
const SOURCE_TYPE_KEY: &str = "src_type";
const MARKER_FIELDS: [&str; 4] = ["version", "type", "count", "items"];
const ITEM_INDEX_KEY: &str = "index";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapabilityIdentity {
    pub message_id: String,
    pub source_generation_id: Option<i64>,
    pub raw_source_log_id: Option<i64>,
    pub source_log_id: Option<i64>,
    pub chat_id: String,
    pub chat_log_id: String,
}

impl CapabilityIdentity {
    pub fn from_incoming(message: &IncomingMessage) -> Self {
        Self {
            message_id: message.message_id.trim().to_owned(),
            source_generation_id: message.source_generation_id,
            raw_source_log_id: message.raw_source_log_id,
            source_log_id: message.source_log_id,
            chat_id: message.room_id.trim().to_owned(),
            chat_log_id: message.chat_log_id.trim().to_owned(),
        }
    }

    fn parts(
        &self,
        kind: MediaKind,
        media_index: usize,
        media_count: usize,
    ) -> Option<MediaRefParts> {
        let generation = self.source_generation_id.filter(|id| *id >= 0)?;
        let raw = self.raw_source_log_id.filter(|id| *id > 0)?;
        let source = self.source_log_id.filter(|id| *id > 0)?;
        let message_id = self.message_id.trim();
        let complete = !message_id.is_empty()
            && canonical_positive_decimal(&self.chat_id)
            && canonical_positive_decimal(&self.chat_log_id);
        complete.then(|| MediaRefParts {
            version: MEDIA_REF_VERSION,
            message_id: message_id.to_owned(),
            source_generation_id: generation,
            raw_source_log_id: raw,
            source_log_id: source,
            chat_id: self.chat_id.clone(),
            chat_log_id: self.chat_log_id.clone(),
            kind: kind.code().to_owned(),
            media_index: i64::try_from(media_index).unwrap_or(i64::MAX),
            media_count: i64::try_from(media_count).unwrap_or(i64::MAX),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid media marker")]
pub struct InvalidMediaMarker {
    pub declared: bool,
}

const DECLARED_INVALID: InvalidMediaMarker = InvalidMediaMarker { declared: true };

pub type MarkerResult = Result<Option<Vec<ImageSource>>, InvalidMediaMarker>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marker {
    kind: MediaKind,
    count: usize,
}

pub fn attachment_declares(attachment: &str, key: &str) -> bool {
    json::declares_member(attachment.trim(), key)
}

pub fn parse_direct_sources(
    message_type: &str,
    attachment: &str,
    identity: &CapabilityIdentity,
) -> MarkerResult {
    let members = outer_members(attachment, DIRECT_KEY)?;
    let Some(raw) = member(&members, DIRECT_KEY) else {
        return Ok(None);
    };
    if member(&members, REFERENCED_KEY).is_some() || member(&members, SELECTOR_KEY).is_some() {
        return Err(DECLARED_INVALID);
    }
    let marker = parse_marker(raw)
        .filter(|marker| marker.kind.code() == message_type.trim())
        .ok_or(DECLARED_INVALID)?;
    bind(marker, identity).map(Some).ok_or(DECLARED_INVALID)
}

pub fn parse_referenced_sources(attachment: &str, identity: &CapabilityIdentity) -> MarkerResult {
    let members = outer_members(attachment, REFERENCED_KEY)?;
    let Some(raw) = member(&members, REFERENCED_KEY) else {
        return Ok(None);
    };
    let selector = member(&members, SELECTOR_KEY).and_then(json::decode_string);
    if member(&members, DIRECT_KEY).is_some()
        || !selector.as_deref().is_some_and(positive_decimal_identity)
    {
        return Err(DECLARED_INVALID);
    }
    let marker = parse_marker(raw).ok_or(DECLARED_INVALID)?;
    let source_type = member(&members, SOURCE_TYPE_KEY)
        .and_then(json::decode_string)
        .filter(|value| value == value.trim())
        .and_then(|value| MediaKind::from_code(&value));
    if source_type != Some(marker.kind) {
        return Err(DECLARED_INVALID);
    }
    bind(marker, identity).map(Some).ok_or(DECLARED_INVALID)
}

fn outer_members<'a>(attachment: &'a str, key: &str) -> Result<Members<'a>, InvalidMediaMarker> {
    let trimmed = attachment.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    json::object_members(trimmed).map_err(|_| InvalidMediaMarker {
        declared: json::declares_member(trimmed, key),
    })
}

fn positive_decimal_identity(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|parsed| parsed > 0)
}

fn parse_marker(raw: &str) -> Option<Marker> {
    let members = json::object_members(raw).ok()?;
    let known = members
        .iter()
        .all(|(name, _)| MARKER_FIELDS.contains(&name.as_ref()));
    if !known || members.len() != MARKER_FIELDS.len() {
        return None;
    }
    let version = member(&members, "version").and_then(json::decode_integer)?;
    let kind_code = member(&members, "type").and_then(json::decode_string)?;
    let count = member(&members, "count")
        .and_then(json::decode_integer)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| (1..=MAX_MEDIA_COUNT).contains(count))?;
    if version != MEDIA_REF_VERSION || kind_code != kind_code.trim() {
        return None;
    }
    let kind = MediaKind::from_code(&kind_code).filter(|kind| !kind.is_single() || count == 1)?;
    let items = json::array_elements(member(&members, "items")?).ok()?;
    let ordered = items.len() == count
        && items
            .iter()
            .enumerate()
            .all(|(position, item)| item_index(item) == Some(position));
    ordered.then_some(Marker { kind, count })
}

fn item_index(item: &str) -> Option<usize> {
    match json::object_members(item).ok()?.as_slice() {
        [(name, raw)] if name == ITEM_INDEX_KEY => {
            json::decode_integer(raw).and_then(|index| usize::try_from(index).ok())
        }
        _ => None,
    }
}

fn bind(marker: Marker, identity: &CapabilityIdentity) -> Option<Vec<ImageSource>> {
    (0..marker.count)
        .map(|index| {
            let parts = identity.parts(marker.kind, index, marker.count)?;
            MediaRef::new(parts).ok().map(ImageSource::Capability)
        })
        .collect()
}
