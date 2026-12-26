use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use crate::guardtext::{Views, normalize_views};

use super::policy::{KindSet, SegmentKind};
use super::rulepack::{LiteralSet, RequiredLiteralFilter};

pub const GUARD_BOUNDARY_MARKER: &str = "\u{E100}";
pub const BOUNDARY_WINDOW_CHARS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiteralSlot {
    Norm,
    Joined,
    AggregateRawNorm,
}

#[derive(Clone, Debug, Default)]
pub struct SegmentLiterals {
    sets: [OnceCell<LiteralSet>; 3],
}

impl SegmentLiterals {
    pub(super) fn retain_matching(&mut self, previous: &Views, current: &Views) {
        for (slot, before, after) in [
            (LiteralSlot::Norm, &previous.norm, &current.norm),
            (LiteralSlot::Joined, &previous.joined, &current.joined),
            (LiteralSlot::AggregateRawNorm, &previous.raw, &current.raw),
        ] {
            if before != after {
                self.sets[slot as usize].take();
            }
        }
    }

    pub fn find(
        &self,
        filter: &RequiredLiteralFilter,
        slot: LiteralSlot,
        text: &str,
    ) -> &LiteralSet {
        self.sets[slot as usize].get_or_init(|| filter.scan(text))
    }
}

#[derive(Debug)]
pub struct MaskedViews {
    pub key: String,
    pub masked: Option<String>,
    pub views: Rc<Views>,
}

#[derive(Debug)]
pub struct Piece {
    pub views: Rc<Views>,
    pub masked: RefCell<Vec<MaskedViews>>,
}

impl Piece {
    pub fn new(views: Rc<Views>) -> Self {
        Self {
            views,
            masked: RefCell::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TailChunk {
    pub kind: SegmentKind,
    pub raw_chars: usize,
    pub norm_chars: usize,
    pub joined_chars: usize,
    pub piece: Option<Rc<Piece>>,
}

#[derive(Clone, Debug)]
pub struct TextSegment {
    pub kind: SegmentKind,
    pub kinds: KindSet,
    pub aggregate: bool,
    pub views: Rc<Views>,
    pub raw_norm: String,
    pub raw_chunks: Vec<TailChunk>,
    pub piece: Option<Rc<Piece>>,
    pub literals: SegmentLiterals,
}

impl TextSegment {
    pub fn new(kind: SegmentKind, views: impl Into<Rc<Views>>) -> Self {
        Self {
            kind,
            kinds: KindSet::default(),
            aggregate: false,
            views: views.into(),
            raw_norm: String::new(),
            raw_chunks: Vec::new(),
            piece: None,
            literals: SegmentLiterals::default(),
        }
    }

    pub fn plain(text: &str) -> Self {
        Self::new(SegmentKind::Plain, normalize_views(text))
    }

    pub fn may_match(&self, filter: &RequiredLiteralFilter) -> bool {
        let Some((norm, joined)) = &filter.segment_masks else {
            return true;
        };
        let matches = |slot, text: &str, mask: &LiteralSet| {
            *mask != LiteralSet::default()
                && self.literals.find(filter, slot, text).intersects(mask)
        };
        self.aggregate
            || matches(LiteralSlot::Norm, &self.views.norm, norm)
            || matches(LiteralSlot::Joined, &self.views.joined, joined)
    }

    pub fn raw_normalized_view(&self) -> &str {
        if self.aggregate {
            &self.raw_norm
        } else {
            &self.views.norm
        }
    }
}

pub fn first_chars(text: &str, limit: usize) -> &str {
    if limit == 0 {
        return "";
    }
    if text.len() <= limit {
        return text;
    }
    text.char_indices()
        .nth(limit)
        .map_or(text, |(index, _)| &text[..index])
}

pub fn last_chars(text: &str, limit: usize) -> &str {
    if limit == 0 {
        return "";
    }
    if text.len() <= limit {
        return text;
    }
    text.char_indices()
        .rev()
        .nth(limit - 1)
        .map_or(text, |(index, _)| &text[index..])
}

pub fn walk_text_segments(text: &str, yield_segment: &mut dyn FnMut(TextSegment)) {
    if !text.contains('>') && !text.contains('`') && !text.contains('~') {
        emit_segment_content(SegmentKind::Plain, text, yield_segment);
        return;
    }
    let mut kind = SegmentKind::Plain;
    let mut fence = None;
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let marker = fence_boundary(trimmed);
        let end = offset + line.len();
        if let Some(open) = fence {
            if marker == Some(open) {
                emit_segment_content(SegmentKind::Code, &text[start..end], yield_segment);
                start = end;
                fence = None;
                kind = SegmentKind::Plain;
            }
        } else {
            let next = if marker.is_some() {
                SegmentKind::Code
            } else if trimmed.starts_with('>') {
                SegmentKind::Quote
            } else {
                SegmentKind::Plain
            };
            if next != kind {
                if start < offset {
                    emit_segment_content(kind, &text[start..offset], yield_segment);
                }
                start = offset;
                kind = next;
            }
            fence = marker;
        }
        offset = end;
    }
    if start < text.len() {
        emit_segment_content(kind, &text[start..], yield_segment);
    }
}

fn emit_segment_content(
    kind: SegmentKind,
    content: &str,
    yield_segment: &mut dyn FnMut(TextSegment),
) {
    let kind = if kind == SegmentKind::Plain && looks_like_config(content) {
        SegmentKind::Config
    } else {
        kind
    };
    if kind != SegmentKind::Plain || !content.contains('`') {
        yield_segment(TextSegment::new(kind, normalize_views(content)));
        return;
    }
    let mut emitted = false;
    for (index, part) in content.split('`').enumerate() {
        if part.is_empty() {
            continue;
        }
        let kind = if index % 2 == 1 {
            SegmentKind::Code
        } else if looks_like_config(part) {
            SegmentKind::Config
        } else {
            SegmentKind::Plain
        };
        yield_segment(TextSegment::new(kind, normalize_views(part)));
        emitted = true;
    }
    if !emitted {
        yield_segment(TextSegment::new(kind, normalize_views(content)));
    }
}

fn fence_boundary(line: &str) -> Option<&'static str> {
    if line.starts_with("```") {
        Some("```")
    } else if line.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

pub fn looks_like_config(text: &str) -> bool {
    if !text.contains('\n') || !text.contains(':') {
        return false;
    }
    let mut keys = [""; 3];
    let mut count = 0;
    for line in text.split('\n') {
        if ["rules:", "pattern:", "weight:"]
            .iter()
            .any(|marker| line.contains(marker))
        {
            return true;
        }
        if let Some(key) = config_line_key(line)
            && !keys[..count]
                .iter()
                .any(|known| known.eq_ignore_ascii_case(key))
        {
            keys[count] = key;
            count += 1;
            if count == keys.len() {
                return true;
            }
        }
    }
    false
}

fn config_line_key(line: &str) -> Option<&str> {
    const SPACES: [char; 5] = [' ', '\t', '\r', '\x0C', '\x0B'];
    let mut value = line.trim_start_matches(SPACES);
    if let Some(rest) = value.strip_prefix('-') {
        value = rest.trim_start_matches(SPACES);
        if value.len() == rest.len() {
            return None;
        }
    }
    let end = value
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        .count();
    if end == 0 {
        return None;
    }
    value[end..]
        .trim_start_matches(SPACES)
        .starts_with(':')
        .then(|| &value[..end])
}
