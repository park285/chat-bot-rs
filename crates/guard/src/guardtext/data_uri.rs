use super::normalize::trim_space;
use super::unicode17;

const DATA_METADATA_WINDOW: usize = 256;

fn lowered_metadata(input: &str, payload_start: usize) -> String {
    let window_start = input.ceil_char_boundary(payload_start.saturating_sub(DATA_METADATA_WINDOW));
    input[window_start..payload_start - 1]
        .chars()
        .map(unicode17::to_lower)
        .collect()
}

fn folds_to_base64(value: &str) -> bool {
    let mut actual = value.chars();
    "base64".chars().all(|expected| {
        actual.next().is_some_and(|value| {
            value.eq_ignore_ascii_case(&expected) || (expected == 's' && value == '\u{17f}')
        })
    }) && actual.next().is_none()
}

pub(super) fn declared_non_text_data_payload(input: &str, payload_start: usize) -> bool {
    if payload_start == 0 || input.as_bytes()[payload_start - 1] != b',' {
        return false;
    }
    let metadata = lowered_metadata(input, payload_start);
    let Some(marker) = metadata.rfind("data:") else {
        return false;
    };
    let mut parts = metadata[marker + "data:".len()..].split(';');
    let media_type = parts.next().unwrap_or_default();
    if !parts.any(|value| folds_to_base64(trim_space(value))) {
        return false;
    }
    is_non_text_media_type(trim_space(media_type))
}

fn is_non_text_media_type(media_type: &str) -> bool {
    if media_type.is_empty() || media_type.starts_with("text/") {
        return false;
    }
    let textual = ["json", "xml", "javascript", "ecmascript", "yaml", "toml"]
        .iter()
        .any(|marker| media_type.contains(marker));
    !(textual || media_type == "application/x-www-form-urlencoded" || media_type == "image/svg+xml")
}
