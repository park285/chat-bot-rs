use iris_client::validate_client_request_id;

use super::digest::sha256_hex;

pub const LONG_TEXT_ERROR: &str = "long-text-error";

pub fn client_request_id_for_canonical(
    message_id: &str,
    phase: &str,
    ordinal: usize,
) -> Option<String> {
    let message_id = message_id.trim();
    if message_id.is_empty() {
        return None;
    }
    let candidate = format!("chatbotrs:v1:{message_id}:{phase}:{ordinal}");
    Some(if validate_client_request_id(&candidate).is_ok() {
        candidate
    } else {
        sha256_hex(candidate.as_bytes())
    })
}
