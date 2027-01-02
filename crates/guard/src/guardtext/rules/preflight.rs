use super::super::base64::{self as b64, is_base64_char};
use super::super::decode::{self, MIN_BASE64_CANDIDATE_LEN};
use super::super::escapes;
use super::super::normalize::normalize_encoding_syntax;
use super::super::surface::{
    MIN_SHORT_BASE64_LEN, has_plausible_short_rule_decode_surface, plausible_short_base64_value,
};
use super::super::{normal_form, unicode17};
use super::space::{MIN_SPLIT_PART_LEN, normalize_single_space_base64};

pub(super) fn normalized_rule_decode_input(input: &str, needed: bool) -> String {
    if !needed {
        return String::new();
    }
    let normalized = normalize_encoding_syntax(input);
    if normalized == input {
        return String::new();
    }
    normalized
}

pub fn has_potential_rule_decode_surface(input: &str) -> bool {
    let preflight = rule_decode_preflight(input);
    if preflight.potential {
        return true;
    }
    if !preflight.may_expose_token() {
        return false;
    }
    let normalized = normalized_rule_decode_input(input, preflight.needs_normalization);
    if !normalized.is_empty()
        && (decode::has_potential_decode_surface(&normalized)
            || has_plausible_short_rule_decode_surface(&normalized))
    {
        return true;
    }
    preflight.may_join_split_tokens()
        && matches!(
            normalize_single_space_base64(input),
            std::borrow::Cow::Owned(_)
        )
}

#[derive(Default)]
pub(super) struct Preflight {
    pub potential: bool,
    pub needs_normalization: bool,
    requires_compatibility_check: bool,
    longest_token: usize,
}

pub(super) fn rule_decode_preflight(input: &str) -> Preflight {
    let bytes = input.as_bytes();
    let mut state = Preflight::default();
    let mut index = 0;
    while index < bytes.len() {
        let value = bytes[index];
        if !value.is_ascii() {
            index = state.scan_non_ascii(input, index);
            continue;
        }
        if is_base64_char(value) {
            index = state.scan_base64(input, index);
            continue;
        }
        if matches!(value, b'%' | b'&' | b'\\') {
            state.potential = true;
        }
        state.needs_normalization |= value.is_ascii_control();
        index += 1;
    }
    if !state.needs_normalization && state.requires_compatibility_check {
        state.needs_normalization = !normal_form::nfkc_quick_check(input);
    }
    if !state.needs_normalization && state.longest_token >= escapes::MIN_BARE_HEX_DIGITS {
        state.needs_normalization = escapes::has_readable_bare_hex(input);
    }
    state
}

impl Preflight {
    pub const fn may_expose_token(&self) -> bool {
        self.longest_token != 0 || self.requires_compatibility_check
    }

    pub const fn may_join_split_tokens(&self) -> bool {
        self.longest_token >= MIN_SPLIT_PART_LEN
    }

    fn scan_base64(&mut self, input: &str, start: usize) -> usize {
        let bytes = input.as_bytes();
        let mut index = start;
        while index < bytes.len() && is_base64_char(bytes[index]) {
            if matches!(bytes[index], b'h' | b'H') && escapes::has_hex_fold_at(bytes, index) {
                self.potential = true;
            }
            index += 1;
        }
        self.longest_token = self.longest_token.max(index - start);
        let end = b64::token_end(bytes, index);
        if !self.potential && plausible_rule_decode_candidate(&input[start..end]) {
            self.potential = true;
        }
        end
    }

    fn scan_non_ascii(&mut self, input: &str, index: usize) -> usize {
        let value = input[index..].chars().next().unwrap_or_default();
        if !unicode17::is_hangul_syllable(value) {
            self.needs_normalization |= unicode17::is_control_or_format(value);
            self.requires_compatibility_check = true;
        }
        index + value.len_utf8()
    }
}

fn plausible_rule_decode_candidate(candidate: &str) -> bool {
    candidate.len() >= MIN_BASE64_CANDIDATE_LEN
        || (candidate.len() >= MIN_SHORT_BASE64_LEN && plausible_short_base64_value(candidate))
}
