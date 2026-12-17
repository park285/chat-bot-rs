use std::collections::{HashSet, VecDeque};
use std::ops::{BitOr, BitOrAssign};

use super::base64::{self, Candidate};
use super::escapes::{self, HEX_PAYLOAD};
use super::{html, semantic};

pub(super) const MAX_DECODE_CANDIDATES: usize = 24;
pub(super) const MIN_BASE64_CANDIDATE_LEN: usize = 20;
pub(super) const MAX_DECODED_CANDIDATE_LEN: usize = 8 << 10;
pub(super) const MAX_DECODED_TOTAL_BYTES: usize = 64 << 10;
pub(super) const MAX_DECODE_DEPTH: usize = 2;
pub(super) const MAX_DECODE_SCANS: usize = 256;
pub(super) const SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES: usize = 1 << 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DecodeStatus(u8);

impl DecodeStatus {
    pub const CANDIDATE_LIMIT: Self = Self(1);
    pub const BYTE_LIMIT: Self = Self(1 << 1);
    pub const DEPTH_LIMIT: Self = Self(1 << 2);
    pub const SCAN_LIMIT: Self = Self(1 << 3);

    pub const fn is_complete(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for DecodeStatus {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for DecodeStatus {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodeResult {
    pub candidates: Vec<String>,
    pub status: DecodeStatus,
    pub(super) standalone_base64: bool,
    pub(super) max_depth: usize,
}

impl DecodeResult {
    pub const fn is_complete(&self) -> bool {
        self.status.is_complete()
    }

    pub(super) fn with_status(status: DecodeStatus) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }

    pub(super) fn with_candidates(candidates: Vec<String>) -> Self {
        Self {
            candidates,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn len(self) -> usize {
        self.end - self.start
    }

    pub fn of(self, input: &str) -> &str {
        &input[self.start..self.end]
    }

    pub const fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }

    pub const fn crosses_boundary_of(self, replacement: Self) -> bool {
        self.overlaps(replacement) && (self.start < replacement.start || self.end > replacement.end)
    }
}

impl From<Candidate> for Span {
    fn from(candidate: Candidate) -> Self {
        Self::new(candidate.start, candidate.end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FamilyKind {
    Base64,
    Percent,
    Html,
    Json,
    Hex,
}

impl FamilyKind {
    pub const fn has_context(self) -> bool {
        matches!(self, Self::Base64 | Self::Hex)
    }

    pub const fn is_whole_context_transform(self) -> bool {
        matches!(self, Self::Percent | Self::Html | Self::Json)
    }
}

pub(super) struct Family<'a> {
    pub kind: FamilyKind,
    pub input: &'a str,
    pub spans: Vec<Span>,
    pub next: usize,
}

impl<'a> Family<'a> {
    pub const fn new(kind: FamilyKind, input: &'a str, spans: Vec<Span>) -> Self {
        Self {
            kind,
            input,
            spans,
            next: 0,
        }
    }

    pub fn current(&self) -> Span {
        self.spans[self.next]
    }

    pub fn attempt(&mut self) -> Option<String> {
        let span = self.spans[self.next];
        self.next += 1;
        let last = self.next == self.spans.len();
        match self.kind {
            FamilyKind::Base64 => base64::decode_base64_candidate(span.of(self.input))
                .and_then(|decoded| String::from_utf8(decoded).ok()),
            FamilyKind::Hex => escapes::decode_hex_payload(span.of(self.input))
                .and_then(|decoded| String::from_utf8(decoded).ok()),
            kind if last => decode_whole_context_transform(kind, self.input),
            _ => None,
        }
    }
}

pub(super) fn decode_whole_context_transform(kind: FamilyKind, input: &str) -> Option<String> {
    match kind {
        FamilyKind::Percent => escapes::decode_percent_runs(input),
        FamilyKind::Html => {
            Some(html::unescape(input).into_owned()).filter(|decoded| decoded != input)
        }
        FamilyKind::Json => escapes::decode_json_string_escapes(input),
        FamilyKind::Base64 | FamilyKind::Hex => None,
    }
}

pub(super) fn round_robin(families: &[Family<'_>]) -> Vec<usize> {
    let remaining: Vec<usize> = families
        .iter()
        .map(|family| family.spans.len() - family.next)
        .collect();
    let rounds = remaining.iter().copied().max().unwrap_or(0);
    let mut order = Vec::new();
    for round in 0..rounds {
        order.extend((0..remaining.len()).filter(|&index| remaining[index] > round));
    }
    order
}

pub(super) fn standard_families(
    input: &str,
    base64_spans: Vec<Span>,
    hex_spans: Vec<Span>,
) -> Vec<Family<'_>> {
    vec![
        Family::new(FamilyKind::Base64, input, base64_spans),
        Family::new(FamilyKind::Percent, input, escapes::percent_spans(input)),
        Family::new(FamilyKind::Html, input, escapes::html_entity_spans(input)),
        Family::new(FamilyKind::Json, input, escapes::json_escape_spans(input)),
        Family::new(FamilyKind::Hex, input, hex_spans),
    ]
}

pub(super) fn has_explicit_decode_syntax(input: &str) -> bool {
    input
        .bytes()
        .any(|byte| matches!(byte, b'%' | b'&' | b'\\'))
        || escapes::contains_hex_fold(input)
}

fn classify_potential_decode_surface(input: &str) -> (bool, bool) {
    if has_explicit_decode_syntax(input) {
        return (true, false);
    }
    base64::candidates(input)
        .find(|candidate| {
            candidate.len() >= MIN_BASE64_CANDIDATE_LEN
                && !semantic::declared_non_text_data_payload(input, candidate.start)
        })
        .map_or((false, false), |candidate| {
            (true, candidate.start == 0 && candidate.end == input.len())
        })
}

pub(super) fn has_potential_decode_surface(input: &str) -> bool {
    classify_potential_decode_surface(input).0
}

pub(super) fn base64_spans_at_least(input: &str, minimum: usize) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut seen_values: HashSet<&str> = HashSet::new();
    let dedup = input.len() >= SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES;
    for candidate in base64::candidates(input) {
        if spans.len() > MAX_DECODE_SCANS {
            break;
        }
        if candidate.len() < minimum
            || semantic::declared_non_text_data_payload(input, candidate.start)
        {
            continue;
        }
        if dedup && !seen_values.insert(candidate.value(input)) {
            continue;
        }
        if base64::decode_readable(candidate.value(input)).is_some() {
            spans.push(candidate.into());
        }
    }
    spans
}

fn decode_surfaces(input: &str, scans: &mut usize, status: &mut DecodeStatus) -> Vec<String> {
    let base64_spans = base64_spans_at_least(input, MIN_BASE64_CANDIDATE_LEN);
    let hex_spans = escapes::standard_hex_spans(input, &HEX_PAYLOAD);
    let mut families = standard_families(input, base64_spans, hex_spans);
    let mut values = Vec::new();
    for index in round_robin(&families) {
        if *scans >= MAX_DECODE_SCANS {
            *status |= DecodeStatus::SCAN_LIMIT;
            return values;
        }
        *scans += 1;
        values.extend(families[index].attempt());
    }
    values
}

struct Expansion {
    result: DecodeResult,
    queue: VecDeque<(String, usize)>,
    visited: HashSet<String>,
    total: usize,
}

impl Expansion {
    fn admit(&mut self, candidate: String, depth: usize) {
        if !base64::is_readable_str(&candidate) {
            return;
        }
        if candidate.len() > MAX_DECODED_CANDIDATE_LEN
            || self.total + candidate.len() > MAX_DECODED_TOTAL_BYTES
        {
            self.result.status |= DecodeStatus::BYTE_LIMIT;
            return;
        }
        if depth >= MAX_DECODE_DEPTH {
            self.result.status |= DecodeStatus::DEPTH_LIMIT;
            return;
        }
        if self.result.candidates.len() >= MAX_DECODE_CANDIDATES {
            self.result.status |= DecodeStatus::CANDIDATE_LIMIT;
            return;
        }
        self.total += candidate.len();
        self.result.max_depth = self.result.max_depth.max(depth + 1);
        self.result.candidates.push(candidate.clone());
        self.queue.push_back((candidate, depth + 1));
    }
}

pub(super) fn decode_candidates(input: &str) -> DecodeResult {
    let (potential, standalone_base64) = classify_potential_decode_surface(input);
    if !potential {
        return DecodeResult::default();
    }
    let mut expansion = Expansion {
        result: DecodeResult {
            standalone_base64,
            ..DecodeResult::default()
        },
        queue: VecDeque::from([(input.to_owned(), 0)]),
        visited: HashSet::from([input.to_owned()]),
        total: 0,
    };
    let mut scans = 0;
    while let Some((text, depth)) = expansion.queue.pop_front() {
        for candidate in decode_surfaces(&text, &mut scans, &mut expansion.result.status) {
            if candidate != text && expansion.visited.insert(candidate.clone()) {
                expansion.admit(candidate, depth);
            }
        }
    }
    expansion.result
}

pub(super) fn replace_span(input: &str, span: Span, decoded: &str) -> String {
    if span.start > span.end || span.end > input.len() {
        return input.to_owned();
    }
    let mut output = String::with_capacity(input.len() - span.len() + decoded.len());
    output.push_str(&input[..span.start]);
    output.push_str(decoded);
    output.push_str(&input[span.end..]);
    output
}
