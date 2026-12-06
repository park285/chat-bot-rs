#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use chatbot::integrations::tossinvest::pinned_routes;
use chatbot::platform::digest::sha256_hex;
use chatbot::platform::jsonstrict::{self, JsonObject};
use chatbot::platform::plaintext::quoted;
use serde::Deserialize;
use serde_json::{Map, Value};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const MAX_SPEC_BYTES: u64 = 4 << 20;
const MAX_PROVENANCE_BYTES: usize = 64 << 10;
const OFFICIAL_SOURCE_URL: &str = "https://openapi.tossinvest.com/openapi-docs/latest/openapi.json";
const REVIEWED_PROVENANCE: &str = include_str!("openapi-provenance.json");

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Provenance {
    pub schema_version: i64,
    #[serde(rename = "sourceURL")]
    pub source_url: String,
    pub retrieved_at: String,
    pub openapi_version: String,
    pub api_version: String,
    pub full_spec_bytes: i64,
    #[serde(rename = "fullSpecSHA256")]
    pub full_spec_sha256: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Info {
    version: Option<String>,
}

type PathItems = BTreeMap<String, Option<Map<String, Value>>>;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Document {
    openapi: Option<String>,
    info: Option<JsonObject<Info>>,
    paths: Option<PathItems>,
}

#[derive(Debug)]
pub enum Error {
    Provenance(String),
    Spec(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provenance(reason) => write!(
                formatter,
                "load reviewed Toss OpenAPI provenance: decode reviewed Toss OpenAPI provenance: {reason}"
            ),
            Self::Spec(reason) => write!(formatter, "check supplied Toss OpenAPI spec: {reason}"),
        }
    }
}

pub fn check(spec: &Path) -> Result<(), Error> {
    let provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).map_err(Error::Provenance)?;
    check_spec(spec, &provenance).map_err(Error::Spec)
}

pub fn decode_provenance(raw: &[u8]) -> Result<Provenance, String> {
    if raw.is_empty() || raw.len() > MAX_PROVENANCE_BYTES {
        return Err(format!(
            "toss OpenAPI provenance bytes = {}, want 1..{MAX_PROVENANCE_BYTES}",
            raw.len()
        ));
    }
    let JsonObject(provenance) = jsonstrict::from_slice::<JsonObject<Provenance>>(raw)
        .map_err(|error| format!("decode Toss OpenAPI provenance: {error}"))?;
    let complete = provenance.schema_version == 1
        && provenance.source_url == OFFICIAL_SOURCE_URL
        && !provenance.openapi_version.is_empty()
        && !provenance.api_version.is_empty()
        && u64::try_from(provenance.full_spec_bytes)
            .is_ok_and(|bytes| (1..=MAX_SPEC_BYTES).contains(&bytes));
    if !complete {
        return Err("toss OpenAPI provenance is incomplete".to_owned());
    }
    OffsetDateTime::parse(&provenance.retrieved_at, &Rfc3339).map_err(|error| {
        format!("toss OpenAPI provenance retrieval timestamp is invalid: {error}")
    })?;
    let canonical = provenance.full_spec_sha256.len() == 64
        && provenance
            .full_spec_sha256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !canonical {
        return Err("toss OpenAPI provenance SHA-256 is not lowercase canonical hex".to_owned());
    }
    Ok(provenance)
}

fn read_spec(path: &Path) -> Result<Vec<u8>, String> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| format!("open file: {error}"))?;
    if !metadata.file_type().is_file() {
        return Err("open file: not a regular file".to_owned());
    }
    let mut data = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_SPEC_BYTES + 1).read_to_end(&mut data))
        .map_err(|error| format!("read file: {error}"))?;
    if u64::try_from(data.len()).map_or(true, |length| length > MAX_SPEC_BYTES) {
        return Err(format!("file exceeds {MAX_SPEC_BYTES} bytes"));
    }
    Ok(data)
}

pub fn check_spec(path: &Path, provenance: &Provenance) -> Result<(), String> {
    let spec = read_spec(path).map_err(|error| format!("read Toss OpenAPI spec: {error}"))?;
    if i64::try_from(spec.len()).ok() != Some(provenance.full_spec_bytes) {
        return Err(format!(
            "toss OpenAPI spec byte size = {}, want {}",
            spec.len(),
            provenance.full_spec_bytes
        ));
    }
    let digest = sha256_hex(&spec);
    if digest != provenance.full_spec_sha256 {
        return Err(format!(
            "toss OpenAPI spec SHA-256 = {digest}, want {}",
            provenance.full_spec_sha256
        ));
    }
    let document =
        decode_document(&spec).map_err(|error| format!("decode Toss OpenAPI spec: {error}"))?;
    check_document(&document, provenance)
}

fn decode_document(spec: &[u8]) -> Result<Document, String> {
    let document: Option<JsonObject<Document>> =
        jsonstrict::from_slice(spec).map_err(|error| error.to_string())?;
    Ok(document.map_or_else(Document::default, |JsonObject(document)| document))
}

fn check_document(document: &Document, provenance: &Provenance) -> Result<(), String> {
    let openapi = document.openapi.as_deref().unwrap_or_default();
    if openapi != provenance.openapi_version {
        return Err(format!(
            "toss OpenAPI version = {}, want {}",
            quoted(openapi),
            quoted(&provenance.openapi_version)
        ));
    }
    let version = document
        .info
        .as_ref()
        .and_then(|JsonObject(info)| info.version.as_deref())
        .unwrap_or_default();
    if version != provenance.api_version {
        return Err(format!(
            "toss API version = {}, want {}",
            quoted(version),
            quoted(&provenance.api_version)
        ));
    }
    let empty = PathItems::new();
    let paths = document.paths.as_ref().unwrap_or(&empty);
    for (method, path) in pinned_routes() {
        let Some(item) = paths.get(path) else {
            return Err(format!(
                "toss OpenAPI operation is missing: {method} {path}"
            ));
        };
        if !item
            .as_ref()
            .is_some_and(|item| item.contains_key(&method.as_str().to_ascii_lowercase()))
        {
            return Err(format!("toss OpenAPI method is missing: {method} {path}"));
        }
    }
    Ok(())
}
