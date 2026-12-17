use chatbot_platform::digest::sha256_hex;

const CLIENT_REQUEST_ID_PREFIX: &str = "chatbotrs:mentions:";
const CLIENT_REQUEST_CLAIM_BYTES: usize = 32;
const SHORT_CLAIM_BYTES: usize = 12;

pub fn canonical_positive_id(raw: &str) -> Option<String> {
    raw.trim()
        .parse::<i64>()
        .ok()
        .filter(|value| *value > 0)
        .map(|value| value.to_string())
}

pub fn claim_id(room_id: &str, target_user_id: &str, return_message_id: &str) -> String {
    let canonical = [room_id, target_user_id, return_message_id]
        .map(str::trim)
        .join("\x1f");
    sha256_hex(canonical.as_bytes())
}

pub fn client_request_id(claim_id: &str) -> String {
    let claim = byte_prefix(claim_id.trim(), CLIENT_REQUEST_CLAIM_BYTES);
    format!("{CLIENT_REQUEST_ID_PREFIX}{claim}")
}

pub fn markdown_sha256(body: &str) -> String {
    sha256_hex(body.as_bytes())
}

pub fn short_claim_id(claim_id: &str) -> &str {
    byte_prefix(claim_id.trim(), SHORT_CLAIM_BYTES)
}

fn byte_prefix(text: &str, max_bytes: usize) -> &str {
    &text[..text.floor_char_boundary(max_bytes)]
}
