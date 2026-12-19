use super::super::base64::{self as b64, is_base64_char};
use super::super::decode::MIN_BASE64_CANDIDATE_LEN;
use super::super::escapes;
use super::super::{normal_form, unicode17};
use super::base64::plausible_short_base64_value;
use super::context::MIN_SHORT_BASE64_LEN;

#[derive(Default)]
struct Preflight {
    potential: bool,
    needs_normalization: bool,
    requires_compatibility_check: bool,
}

pub(super) fn rule_decode_preflight(input: &str) -> (bool, bool) {
    let bytes = input.as_bytes();
    let mut state = Preflight::default();
    let mut index = 0;
    while index < bytes.len() {
        let value = bytes[index];
        if is_base64_char(value) {
            index = state.scan_base64(input, index);
            continue;
        }
        if matches!(value, b'%' | b'&' | b'\\') {
            state.potential = true;
        }
        if value.is_ascii() {
            state.needs_normalization = state.needs_normalization || value < b' ' || value == 0x7f;
            index += 1;
            continue;
        }
        index = state.scan_non_ascii(input, index);
    }
    if !state.needs_normalization && state.requires_compatibility_check {
        state.needs_normalization = !normal_form::nfkc_quick_check(input);
    }
    if !state.needs_normalization {
        state.needs_normalization = escapes::has_readable_bare_hex(input);
    }
    (state.potential, state.needs_normalization)
}

impl Preflight {
    fn scan_base64(&mut self, input: &str, start: usize) -> usize {
        let bytes = input.as_bytes();
        let mut index = start;
        while index < bytes.len() && is_base64_char(bytes[index]) {
            self.potential = self.potential || escapes::has_hex_fold_at(bytes, index);
            index += 1;
        }
        let end = b64::token_end(bytes, index);
        if !self.potential && plausible_rule_decode_candidate(&input[start..end]) {
            self.potential = true;
        }
        end
    }

    fn scan_non_ascii(&mut self, input: &str, index: usize) -> usize {
        let value = input[index..].chars().next().unwrap_or_default();
        self.needs_normalization =
            self.needs_normalization || unicode17::is_control_or_format(value);
        self.requires_compatibility_check =
            self.requires_compatibility_check || !('\u{ac00}'..='\u{d7a3}').contains(&value);
        index + value.len_utf8()
    }
}

fn plausible_rule_decode_candidate(candidate: &str) -> bool {
    candidate.len() >= MIN_BASE64_CANDIDATE_LEN
        || (candidate.len() >= MIN_SHORT_BASE64_LEN && plausible_short_base64_value(candidate))
}
