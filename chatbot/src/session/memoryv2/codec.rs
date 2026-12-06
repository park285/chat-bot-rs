use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::error::Category;

use super::memtypes::{CanonicalState, Patch, Turn};
use crate::platform::digest::sha256_hex;
use crate::platform::jsonstrict::{self, JsonObject};

pub const MAX_PATCH_OUTPUT_BYTES: usize = 1 << 20;
pub const MAX_PATCH_JSON_DEPTH: usize = 8;

#[derive(Debug)]
pub enum PatchDecodeError {
    TooLarge {
        bytes: usize,
    },
    TooDeep,
    Json {
        category: Category,
        line: usize,
        column: usize,
    },
}

impl PatchDecodeError {
    fn json(source: &serde_json::Error) -> Self {
        Self::Json {
            category: source.classify(),
            line: source.line(),
            column: source.column(),
        }
    }
}

impl fmt::Display for PatchDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { bytes } => write!(
                formatter,
                "patch output is {bytes} bytes; the limit is {MAX_PATCH_OUTPUT_BYTES}"
            ),
            Self::TooDeep => write!(
                formatter,
                "patch output nests deeper than {MAX_PATCH_JSON_DEPTH} levels"
            ),
            Self::Json {
                category,
                line,
                column,
            } => write!(
                formatter,
                "decode patch response: {category:?} error at line {line} column {column}"
            ),
        }
    }
}

impl std::error::Error for PatchDecodeError {}

pub fn encode<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string(value)
}

pub fn decode<T: DeserializeOwned + Default>(raw: &str) -> Result<T, serde_json::Error> {
    jsonstrict::from_str::<Option<JsonObject<T>>>(raw)
        .map(|value| value.map_or_else(T::default, |JsonObject(value)| value))
}

pub fn decode_turn(raw: &str) -> Result<Turn, serde_json::Error> {
    jsonstrict::from_str::<JsonObject<Turn>>(raw).map(|JsonObject(turn)| turn)
}

pub fn encode_state(state: &CanonicalState) -> Result<(String, String), serde_json::Error> {
    let json = encode(state)?;
    let hash = sha256_hex(json.as_bytes());
    Ok((json, hash))
}

pub fn decode_patch(text: &str) -> Result<Patch, PatchDecodeError> {
    if text.len() > MAX_PATCH_OUTPUT_BYTES {
        return Err(PatchDecodeError::TooLarge { bytes: text.len() });
    }
    if nesting_depth(text.as_bytes()) > MAX_PATCH_JSON_DEPTH {
        return Err(PatchDecodeError::TooDeep);
    }
    decode(text).map_err(|source| PatchDecodeError::json(&source))
}

fn nesting_depth(bytes: &[u8]) -> usize {
    let mut depth = 0_usize;
    let mut deepest = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in bytes {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

pub struct SegmentRecord<'a> {
    pub from_turn_id: i64,
    pub to_turn_id: i64,
    pub from_exchange_id: i64,
    pub to_exchange_id: i64,
    pub next_summary_version: i64,
    pub segment_summary: &'a str,
    pub patch_json: &'a str,
    pub state_hash: &'a str,
}

pub fn encode_segment(record: &SegmentRecord<'_>) -> Result<String, serde_json::Error> {
    let fields = BTreeMap::from([
        ("checkpoint_state_json", String::new()),
        ("from_exchange_id", record.from_exchange_id.to_string()),
        ("from_turn_id", record.from_turn_id.to_string()),
        (
            "next_summary_version",
            record.next_summary_version.to_string(),
        ),
        ("patch_json", record.patch_json.to_owned()),
        ("segment_summary", record.segment_summary.to_owned()),
        ("state_hash", record.state_hash.to_owned()),
        ("to_exchange_id", record.to_exchange_id.to_string()),
        ("to_turn_id", record.to_turn_id.to_string()),
    ]);
    encode(&fields)
}
