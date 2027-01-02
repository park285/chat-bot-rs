use std::collections::{HashMap, HashSet};
use std::fmt;

use chatbot_platform::jsonstrict::{self, RawJson};
use serde::Deserialize;
use serde::de::{Deserializer as _, Error as _, IgnoredAny, MapAccess, Visitor};
use thiserror::Error;

use super::limits::{MAX_MEDIA_COUNT, MEDIA_REF_VERSION};
use super::media_ref::{MediaKind, MediaRef, MediaRefParts, canonical_positive_decimal};
use super::source::ImageSource;
use chatbot_features::types::IncomingMessage;

const DIRECT_KEY: &str = "media";
const REFERENCED_KEY: &str = "src_media";
const SELECTOR_KEY: &str = "srcLogId";
const SOURCE_TYPE_KEY: &str = "src_type";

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

type Members = HashMap<String, RawJson>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marker {
    kind: MediaKind,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireMarker {
    version: i64,
    #[serde(rename = "type")]
    kind: String,
    count: usize,
    items: Vec<WireItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireItem {
    index: usize,
}

struct MemberSearch<'a> {
    wanted: &'a str,
    reached: &'a mut bool,
}

impl<'de> Visitor<'de> for MemberSearch<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<(), A::Error> {
        let mut seen = HashSet::new();
        while let Some(name) = members.next_key::<String>()? {
            if name == self.wanted {
                *self.reached = true;
                return Ok(());
            }
            if !seen.insert(name) {
                return Err(A::Error::custom("duplicate member"));
            }
            members.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }
}

pub fn attachment_declares(attachment: &str, key: &str) -> bool {
    let mut reached = false;
    let search = MemberSearch {
        wanted: key,
        reached: &mut reached,
    };
    let _ = serde_json::Deserializer::from_str(attachment.trim()).deserialize_map(search);
    reached
}

fn string(members: &Members, key: &str) -> Option<String> {
    jsonstrict::from_str(members.get(key)?.as_str()).ok()
}

pub fn parse_direct_sources(
    message_type: &str,
    attachment: &str,
    identity: &CapabilityIdentity,
) -> MarkerResult {
    let members = outer_members(attachment, DIRECT_KEY)?;
    let Some(raw) = members.get(DIRECT_KEY) else {
        return Ok(None);
    };
    if members.contains_key(REFERENCED_KEY) || members.contains_key(SELECTOR_KEY) {
        return Err(DECLARED_INVALID);
    }
    let marker = parse_marker(raw)
        .filter(|marker| marker.kind.code() == message_type.trim())
        .ok_or(DECLARED_INVALID)?;
    bind(marker, identity).map(Some).ok_or(DECLARED_INVALID)
}

pub fn parse_referenced_sources(attachment: &str, identity: &CapabilityIdentity) -> MarkerResult {
    let members = outer_members(attachment, REFERENCED_KEY)?;
    let Some(raw) = members.get(REFERENCED_KEY) else {
        return Ok(None);
    };
    let selector = string(&members, SELECTOR_KEY);
    if members.contains_key(DIRECT_KEY)
        || !selector.as_deref().is_some_and(positive_decimal_identity)
    {
        return Err(DECLARED_INVALID);
    }
    let marker = parse_marker(raw).ok_or(DECLARED_INVALID)?;
    let source_type = string(&members, SOURCE_TYPE_KEY)
        .filter(|value| value == value.trim())
        .and_then(|value| MediaKind::from_code(&value));
    if source_type != Some(marker.kind) {
        return Err(DECLARED_INVALID);
    }
    bind(marker, identity).map(Some).ok_or(DECLARED_INVALID)
}

fn outer_members(attachment: &str, key: &str) -> Result<Members, InvalidMediaMarker> {
    let trimmed = attachment.trim();
    if trimmed.is_empty() {
        return Ok(Members::new());
    }
    jsonstrict::from_str(trimmed).map_err(|_| InvalidMediaMarker {
        declared: attachment_declares(trimmed, key),
    })
}

fn positive_decimal_identity(value: &str) -> bool {
    !value.starts_with('0')
        && !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|parsed| parsed > 0)
}

fn parse_marker(raw: &RawJson) -> Option<Marker> {
    let wire: WireMarker = jsonstrict::from_str(raw.as_str()).ok()?;
    let count = wire.count;
    let kind = MediaKind::from_code(&wire.kind).filter(|kind| !kind.is_single() || count == 1)?;
    let ordered = wire.items.len() == count
        && wire
            .items
            .iter()
            .enumerate()
            .all(|(position, item)| item.index == position);
    (wire.version == MEDIA_REF_VERSION && (1..=MAX_MEDIA_COUNT).contains(&count) && ordered)
        .then_some(Marker { kind, count })
}

fn bind(marker: Marker, identity: &CapabilityIdentity) -> Option<Vec<ImageSource>> {
    (0..marker.count)
        .map(|index| {
            let parts = identity.parts(marker.kind, index, marker.count)?;
            MediaRef::new(parts).ok().map(ImageSource::Capability)
        })
        .collect()
}
