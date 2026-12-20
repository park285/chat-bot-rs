use base64ct::{Base64, Encoding};
use chatbot_platform::digest::{sha256, sha256_parts};
use serde_json::Value;

use crate::storage::draw_context::record::{Decoded, decode};
use crate::storage::draw_context::{StateError, scope_keys};
use crate::storage::statedb::unix_ms;
use std::time::SystemTime;

pub struct Normalized {
    pub blob_id: [u8; 32],
    pub image_data: Vec<u8>,
    pub mime_type: String,
    pub metadata: Vec<u8>,
}

pub struct Coordinates<'a> {
    pub scope_id: &'a [u8],
    pub owner_id: &'a [u8],
    pub stored_at: i64,
}

impl Coordinates<'_> {
    fn validate(&self, decoded: &Decoded) -> Result<(), StateError> {
        let scopes = scope_keys(&decoded.meta)?;
        if self.owner_id != sha256(decoded.meta.user_id.trim().as_bytes())
            || !scopes
                .iter()
                .any(|scope| self.scope_id == sha256(scope.as_bytes()))
            || self.stored_at != unix_ms(decoded.stored_at)
        {
            return Err(StateError::Invalid("legacy image coordinates do not match"));
        }
        Ok(())
    }
}

pub struct Payload<'a> {
    pub image_data: &'a [u8],
    pub mime_type: &'a str,
    pub metadata: &'a [u8],
}

impl Payload<'_> {
    pub fn verified_id(
        &self,
        coordinates: &Coordinates<'_>,
        now: SystemTime,
    ) -> Result<[u8; 32], StateError> {
        let decoded = decode(self.image_data.len(), self.mime_type, self.metadata, now)?;
        coordinates.validate(&decoded)?;
        Ok(sha256_parts(&[
            coordinates.owner_id,
            self.mime_type.as_bytes(),
            self.metadata,
            self.image_data,
        ]))
    }
}

pub fn normalize(
    raw: &[u8],
    coordinates: &Coordinates<'_>,
    now: SystemTime,
) -> Result<Normalized, StateError> {
    let mut metadata: Value = chatbot_platform::jsonstrict::from_slice(raw)
        .map_err(|_| StateError::Invalid("malformed legacy image record"))?;
    let image = metadata
        .as_object_mut()
        .and_then(|record| record.remove("image"))
        .ok_or(StateError::Invalid("legacy image is missing"))?;
    let data = image
        .get("data")
        .and_then(Value::as_str)
        .ok_or(StateError::Invalid("legacy image data is missing"))?;
    let image_data = Base64::decode_vec(data)
        .map_err(|_| StateError::Invalid("legacy image data is malformed"))?;
    let mime_type = image
        .get("mimeType")
        .and_then(Value::as_str)
        .ok_or(StateError::Invalid("legacy image MIME type is missing"))?
        .to_owned();
    let metadata = serde_json::to_vec(&metadata).map_err(|_| StateError::Encoding)?;
    let blob_id = Payload {
        image_data: &image_data,
        mime_type: &mime_type,
        metadata: &metadata,
    }
    .verified_id(coordinates, now)?;
    let normalized = Normalized {
        blob_id,
        image_data,
        mime_type,
        metadata,
    };
    Ok(normalized)
}
