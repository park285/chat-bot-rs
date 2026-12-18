use super::super::base64::{self as b64, decode_readable, is_encoded_value_byte, is_readable_str};
use super::super::context::{ContextCandidate, ContextDecoder, Entry};
use super::super::contribution::{Reading, looks_like_embedded_base64};
use super::super::decode::{
    DecodeStatus, FamilyKind, MAX_DECODE_DEPTH, MAX_DECODE_SCANS, MAX_DECODED_CANDIDATE_LEN, Span,
    replace_span,
};
use super::super::escapes;
use super::base64::plausible_short_base64_value;
use super::context::{
    MAX_SHORT_BASE64_CANDIDATE_LEN, MIN_SHORT_BASE64_LEN, has_plausible_short_rule_decode_surface,
    short_rule_candidate_contribution,
};
use super::hex::short_rule_hex_spans;

fn plausible_rule_expansion_base64(value: &str) -> bool {
    if value.len() < MIN_SHORT_BASE64_LEN {
        return false;
    }
    if value.len() <= MAX_SHORT_BASE64_CANDIDATE_LEN {
        return plausible_short_base64_value(value);
    }
    looks_like_embedded_base64(value)
}

const fn encoded_value_has_token_boundaries(input: &[u8], start: usize, end: usize) -> bool {
    (start == 0 || !is_encoded_value_byte(input[start - 1]))
        && (end == input.len() || !is_encoded_value_byte(input[end]))
}

fn root_has_token(root: &str, value: &str) -> bool {
    let mut offset = 0;
    while let Some(relative) = root.get(offset..).and_then(|rest| rest.find(value)) {
        let start = offset + relative;
        if encoded_value_has_token_boundaries(root.as_bytes(), start, start + value.len()) {
            return true;
        }
        offset = start + 1;
        while !root.is_char_boundary(offset) {
            offset += 1;
        }
    }
    false
}

impl ContextDecoder<'_> {
    pub(super) fn defer_rule_expansion(&mut self, current: &Entry, candidate: String) -> bool {
        if candidate == current.text
            || self.visited.contains(&candidate)
            || !is_readable_str(&candidate)
        {
            return false;
        }
        if candidate.len() > MAX_DECODED_CANDIDATE_LEN {
            self.session.merge(DecodeStatus::BYTE_LIMIT);
            return false;
        }
        if current.depth >= MAX_DECODE_DEPTH {
            self.session.merge(DecodeStatus::DEPTH_LIMIT);
            return false;
        }
        if self.queue.len() - self.cursor >= MAX_DECODE_SCANS {
            self.session.merge(DecodeStatus::SCAN_LIMIT);
            return false;
        }
        self.visited.insert(candidate.clone());
        self.queue.push(Entry {
            text: candidate,
            depth: current.depth + 1,
        });
        true
    }

    pub(in super::super) fn observe_rule_expansion(
        &mut self,
        current: &Entry,
        candidate: &ContextCandidate,
    ) -> bool {
        if candidate.bounded.is_some()
            || candidate.decoded_may_contribute
            || candidate.context_may_contribute
        {
            return false;
        }
        let Some(span) = candidate
            .span
            .filter(|_| candidate.kind.is_some_and(FamilyKind::has_context))
        else {
            return false;
        };
        let contextual = if candidate.contextual.is_empty() {
            replace_span(&current.text, span, &candidate.decoded)
        } else {
            candidate.contextual.clone()
        };
        if has_plausible_short_rule_decode_surface(&candidate.decoded) {
            if current.depth >= 1 && self.root_contains_value(span.of(&current.text)) {
                return false;
            }
            return self.defer_rule_expansion(current, contextual);
        }
        let replacement = Span::new(span.start, span.start + candidate.decoded.len());
        if !self.rule_expansion_cross_boundary_may_contribute(&contextual, replacement) {
            return false;
        }
        self.defer_rule_expansion(current, contextual)
    }

    pub(super) fn rule_expansion_cross_boundary_may_contribute(
        &mut self,
        input: &str,
        replacement: Span,
    ) -> bool {
        self.rule_expansion_cross_boundary_hex(input, replacement)
            || self.rule_expansion_cross_boundary_base64(input, replacement)
    }

    fn rule_expansion_cross_boundary_hex(&mut self, input: &str, replacement: Span) -> bool {
        if !escapes::contains_hex_fold(input) {
            return false;
        }
        for span in short_rule_hex_spans(input) {
            let surface = Span::new(escapes::contextual_hex_start(input, span.start), span.end);
            if !surface.crosses_boundary_of(replacement) {
                continue;
            }
            if !self.session.consume_decode(span.len()) {
                return false;
            }
            let Some(decoded) = escapes::decode_hex_readable(span.of(input)) else {
                continue;
            };
            if self.rule_expansion_candidate_may_contribute(input, surface, &decoded) {
                return true;
            }
        }
        false
    }

    fn rule_expansion_cross_boundary_base64(&mut self, input: &str, replacement: Span) -> bool {
        for candidate in b64::candidates(input) {
            let span = Span::from(candidate);
            if !plausible_rule_expansion_base64(candidate.value(input))
                || !span.crosses_boundary_of(replacement)
            {
                continue;
            }
            if !self.session.consume_decode(candidate.len()) {
                return false;
            }
            let Some(decoded) = decode_readable(candidate.value(input)) else {
                continue;
            };
            if self.rule_expansion_candidate_may_contribute(input, span, &decoded) {
                return true;
            }
        }
        false
    }

    fn rule_expansion_candidate_may_contribute(
        &mut self,
        input: &str,
        span: Span,
        decoded: &str,
    ) -> bool {
        let reading = Reading {
            input,
            span,
            decoded,
        };
        let contribute = self.session.matchers.contribute;
        let (_, contributes, status) =
            short_rule_candidate_contribution(&mut self.session.work, reading, contribute);
        self.session.merge(status);
        contributes && self.session.complete()
    }

    pub(super) fn root_contains_value(&self, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        self.roots.iter().any(|root| root_has_token(root, value))
    }
}
