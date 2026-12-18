use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::admission::contextual_admission_details;
use super::base64::{decode_readable, is_base64_char, is_encoded_value_byte, is_readable_str};
use super::decode::{
    DecodeStatus, MAX_DECODE_SCANS, Span, has_explicit_decode_syntax, replace_span,
};
use super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::filtered::{Base64Plan, filtered_base64_spans};
use super::normalize::normalize_encoding_syntax;
use super::rules::{
    has_potential_rule_decode_surface, normalize_single_space_base64, short_rule_base64_spans,
};
use super::work::{
    EVERY_READING, Matchers, REGION_CONTEXT_BYTES, RegionEvidence, RegionVisitor, Session, Share,
    SpanContextSeen, Work, WorkUnits,
};
use super::{html, normal_form};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleDecodeRegion {
    pub start: usize,
    pub end: usize,
    pub readings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionStep {
    pub start: usize,
    pub end: usize,
    pub expansion: Rc<RegionExpansion>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegionContext {
    Independent,
    Coupled(String),
    Unbounded,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RegionExpansion {
    pub readings: Vec<Rc<str>>,
    pub observed: Vec<String>,
    pub status: DecodeStatus,
}

pub struct RuleRegionDecoder {
    work: Work,
    regions: HashMap<String, Rc<RegionExpansion>>,
}

impl Default for RuleRegionDecoder {
    fn default() -> Self {
        Self {
            work: Work::with_context_limit(REGION_CONTEXT_BYTES),
            regions: HashMap::new(),
        }
    }
}

impl RuleRegionDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn grant_share(&mut self, bytes: usize) -> Share {
        self.work.grant(bytes)
    }

    pub const fn restore_share(&mut self, previous: Share) {
        self.work.restore(previous);
    }

    pub const fn charged(&self) -> WorkUnits {
        self.work.charged()
    }

    pub fn reserve_context(&mut self, bytes: usize) -> DecodeStatus {
        let mut status = DecodeStatus::default();
        self.work.consume_context(&mut status, bytes);
        status
    }

    pub(super) const fn proof_work(&mut self) -> &mut Work {
        self.work.region_interiors = true;
        &mut self.work
    }

    pub fn walk(
        &mut self,
        input: &str,
        evidence: RegionEvidence<'_>,
        visit: RegionVisitor<'_>,
    ) -> DecodeStatus {
        let mut status = DecodeStatus::default();
        let mut position = 0;
        while let Some(step) = self.next_region(input, &mut position) {
            let expansion = &step.expansion;
            for value in &expansion.observed {
                evidence(step.start, step.end, value);
            }
            status |= expansion.status;
            if !expansion.readings.is_empty() {
                visit(RuleDecodeRegion {
                    start: step.start,
                    end: step.end,
                    readings: expansion.readings.iter().map(ToString::to_string).collect(),
                });
            }
        }
        status
    }

    pub fn next_region(&mut self, input: &str, position: &mut usize) -> Option<RegionStep> {
        self.work.region_interiors = true;
        while *position < input.len() {
            let start = *position;
            let end = rule_region_end(input, start);
            if end == start {
                *position += rule_region_gap(input, start);
                continue;
            }
            *position = end;
            let expansion = self.expand_region(&input[start..end]);
            return Some(RegionStep {
                start,
                end,
                expansion,
            });
        }
        None
    }

    fn expand_region(&mut self, text: &str) -> Rc<RegionExpansion> {
        if let Some(expansion) = self.regions.get(text) {
            return Rc::clone(expansion);
        }
        let expansion = Rc::new(if has_potential_rule_decode_surface(text) {
            let previous = self.work.grant(text.len());
            let expansion = self.decode_region(text);
            self.work.restore(previous);
            expansion
        } else {
            RegionExpansion::default()
        });
        self.regions.insert(text.to_owned(), Rc::clone(&expansion));
        expansion
    }

    fn decode_region(&mut self, text: &str) -> RegionExpansion {
        self.work.ensure_memos();
        let mut region = RegionDecoder {
            session: Session::new(
                Matchers::contributing(Some(EVERY_READING)),
                std::mem::take(&mut self.work),
            ),
            visited: HashSet::from([text.to_owned()]),
            queue: vec![text.to_owned()],
            readings: Vec::new(),
            observed: Vec::new(),
        };
        region.expand();
        self.work = std::mem::take(&mut region.session.work);
        RegionExpansion {
            readings: region.readings.into_iter().map(Rc::from).collect(),
            observed: region.observed,
            status: region.session.status,
        }
    }
}

struct RegionDecoder<'m> {
    session: Session<'m>,
    visited: HashSet<String>,
    queue: Vec<String>,
    readings: Vec<String>,
    observed: Vec<String>,
}

impl RegionDecoder<'_> {
    fn expand(&mut self) {
        let mut cursor = 0;
        while cursor < self.queue.len() {
            let current = self.queue[cursor].clone();
            cursor += 1;
            self.standard(&current);
            self.base64(&current);
            self.hex(&current);
        }
    }

    fn standard(&mut self, current: &str) {
        if current.contains('%')
            && let Some(decoded) = escapes::decode_percent_runs(current)
        {
            self.admit(current, decoded.clone(), &decoded);
        }
        let decoded = html::unescape(current);
        if decoded != current {
            let decoded = decoded.into_owned();
            self.admit(current, decoded.clone(), &decoded);
        }
        if let Some(decoded) = escapes::decode_json_string_escapes(current) {
            self.admit(current, decoded.clone(), &decoded);
        }
    }

    fn base64(&mut self, current: &str) {
        let searched = without_hex_payloads(current);
        let mut seen = SpanContextSeen::for_input(&searched);
        let mut spans =
            filtered_base64_spans(&mut self.session, &mut seen, &searched, Base64Plan::Rule);
        let short = short_rule_base64_spans(&mut self.session, &mut seen, &searched);
        if spans.len() > MAX_DECODE_SCANS || short.len() > MAX_DECODE_SCANS {
            self.session.merge(DecodeStatus::SCAN_LIMIT);
        }
        spans.extend(short);
        for span in spans {
            if let Some(value) = self.decoded_base64(span.of(current)) {
                self.admit_span(current, span, &value);
            }
        }
    }

    fn decoded_base64(&self, encoded: &str) -> Option<String> {
        if let Some(value) = self
            .session
            .work
            .base64_memo
            .as_ref()
            .and_then(|memo| memo.get(encoded))
        {
            return Some(value.clone()).filter(|value| !value.is_empty());
        }
        decode_readable(encoded)
    }

    fn hex(&mut self, current: &str) {
        let spans = escapes::standard_hex_spans(current, &SHORT_HEX_PAYLOAD);
        if spans.len() > MAX_DECODE_SCANS {
            self.session.merge(DecodeStatus::SCAN_LIMIT);
        }
        for mut span in spans {
            if !self.session.consume_decode(span.len()) {
                return;
            }
            let Some(decoded) = escapes::decode_hex_readable(span.of(current)) else {
                continue;
            };
            span.start = escapes::contextual_hex_start(current, span.start);
            self.admit_span(current, span, &decoded);
        }
    }

    fn admit_span(&mut self, current: &str, span: Span, value: &str) {
        let bytes = current.len() - span.len() + value.len();
        if !self.session.consume_context(bytes) {
            return;
        }
        self.admit(current, replace_span(current, span, value), value);
    }

    fn admit(&mut self, current: &str, candidate: String, standalone: &str) {
        if candidate == current
            || !self.visited.insert(candidate.clone())
            || !is_readable_str(&candidate)
        {
            return;
        }
        if !self
            .session
            .consume_context(candidate.len() + standalone.len())
        {
            return;
        }
        self.observed.push(standalone.to_owned());
        if candidate != standalone {
            self.observed.push(candidate.clone());
        }
        self.readings.push(candidate.clone());
        self.queue.push(candidate);
    }
}

fn without_hex_payloads(text: &str) -> String {
    if !escapes::contains_hex_fold(text) {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut masked = bytes.to_vec();
    for span in escapes::standard_hex_spans(text, &SHORT_HEX_PAYLOAD) {
        if span.end < bytes.len() && is_base64_char(bytes[span.end]) {
            continue;
        }
        masked[span.start..span.end].fill(b' ');
    }
    String::from_utf8(masked).unwrap_or_else(|_| text.to_owned())
}

pub fn has_independent_rule_regions(input: &str) -> bool {
    let mut count = 0;
    let mut position = 0;
    while position < input.len() {
        let end = rule_region_end(input, position);
        if end == position {
            position += rule_region_gap(input, position);
            continue;
        }
        if has_potential_rule_decode_surface(&input[position..end]) {
            count += 1;
            if count == 2 {
                return true;
            }
        }
        position = end;
    }
    false
}

pub fn rule_decode_inputs(input: &str) -> Vec<String> {
    let mut inputs = vec![input.to_owned()];
    let normalized = normalize_encoding_syntax(input);
    if normalized != input {
        inputs.push(normalized);
    }
    for value in inputs.clone() {
        if let std::borrow::Cow::Owned(joined) = normalize_single_space_base64(&value)
            && !inputs.contains(&joined)
        {
            inputs.push(joined);
        }
    }
    inputs
}

fn context_crosses_replacement(context: &str, replacement: Span) -> bool {
    let hex = escapes::standard_hex_spans(context, &SHORT_HEX_PAYLOAD)
        .into_iter()
        .map(|span| Span::new(escapes::contextual_hex_start(context, span.start), span.end));
    let standard = escapes::percent_spans(context)
        .into_iter()
        .chain(escapes::html_entity_spans(context))
        .chain(escapes::json_escape_spans(context));
    hex.chain(standard)
        .any(|span| span.crosses_boundary_of(replacement))
}

pub fn region_end_is_stable(input: &str, end: usize) -> bool {
    end >= input.len() || normal_form::nfkc_boundary_before(&input[end..])
}

pub fn reading_needs_region_context(reading: &str) -> bool {
    !normal_form::nfkc_boundary_before(reading) || has_explicit_decode_syntax(reading)
}

pub fn rule_region_context(input: &str, region: &RuleDecodeRegion, reading: &str) -> RegionContext {
    let unstable =
        !normal_form::nfkc_boundary_before(reading) || !region_end_is_stable(input, region.end);
    if !unstable && !has_explicit_decode_syntax(reading) {
        return RegionContext::Independent;
    }
    let Some((context, replacement)) =
        contextual_admission_details(input, Span::new(region.start, region.end), reading)
    else {
        return RegionContext::Unbounded;
    };
    if unstable || context_crosses_replacement(&context, replacement) {
        return RegionContext::Coupled(context);
    }
    RegionContext::Independent
}

fn rule_region_step(input: &str, end: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let next = hex_region_end(input, end);
    if next > end {
        return Some(next);
    }
    if is_encoded_value_byte(bytes[end]) {
        return Some(end + 1);
    }
    if bytes[end] == b'%'
        && end + 2 < bytes.len()
        && escapes::is_hex(bytes[end + 1])
        && escapes::is_hex(bytes[end + 2])
    {
        return Some(end + 3);
    }
    if bytes[end] == b'&' {
        return escapes::supported_html_entity_end(input, end);
    }
    if bytes[end] == b'\\' {
        return rule_json_escape_end(bytes, end).filter(|&next| next > end);
    }
    None
}

fn rule_region_end(input: &str, start: usize) -> usize {
    let mut end = start;
    while end < input.len() {
        match rule_region_step(input, end) {
            Some(next) => end = next,
            None => break,
        }
    }
    end
}

fn hex_region_end(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let preceded =
        start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
    if !escapes::has_hex_fold_at(bytes, start) || preceded {
        return start;
    }
    let mut end = start + 3;
    while end < bytes.len() && escapes::is_context_space(bytes[end]) {
        end += 1;
    }
    if end == bytes.len() || bytes[end] != b':' {
        return start;
    }
    end += 1;
    while end < bytes.len()
        && (escapes::is_hex(bytes[end])
            || escapes::is_context_space(bytes[end])
            || b",:-".contains(&bytes[end]))
    {
        end += 1;
    }
    let mut slice_end = bytes.len().min(end + 1);
    while !input.is_char_boundary(slice_end) {
        slice_end += 1;
    }
    match SHORT_HEX_PAYLOAD.captures(&input[start..slice_end]) {
        Some(captures) if captures.get(0).is_some_and(|whole| whole.start() == 0) => captures
            .get(1)
            .map_or(start, |payload| start + payload.end()),
        _ => start,
    }
}

fn rule_json_escape_end(bytes: &[u8], start: usize) -> Option<usize> {
    match bytes.get(start + 1)? {
        b'"' | b'\\' | b'/' | b'b' | b'f' => Some(start + 2),
        b'u' => {
            escapes::decode_unicode_escape(&bytes[start..]).map(|(_, consumed)| start + consumed)
        }
        _ => None,
    }
}

fn rule_region_gap(input: &str, position: usize) -> usize {
    let bytes = input.as_bytes();
    if bytes[position] == b'\\'
        && bytes
            .get(position + 1)
            .is_some_and(|next| b"nrt".contains(next))
    {
        return 2;
    }
    input[position..].chars().next().map_or(1, char::len_utf8)
}
