use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use crate::platform::guardtext::{Views, normalize_view, normalize_views};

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

#[derive(Debug, Default)]
pub struct SegmentLiterals {
    sets: [Option<LiteralSet>; 3],
}

impl SegmentLiterals {
    pub fn find(
        &mut self,
        filter: &RequiredLiteralFilter,
        slot: LiteralSlot,
        text: &str,
    ) -> LiteralSet {
        *self.sets[slot as usize].get_or_insert_with(|| filter.scan(text))
    }
}

#[derive(Debug)]
pub struct MaskedViews {
    pub key: String,
    pub masked: String,
    pub views: Rc<Views>,
    pub changed: bool,
}

#[derive(Debug)]
pub struct Piece {
    pub views: Rc<Views>,
    pub masked: RefCell<Vec<MaskedViews>>,
    raw_norm: OnceCell<String>,
    pub literals: Rc<RefCell<SegmentLiterals>>,
}

impl Piece {
    pub fn new(views: Rc<Views>) -> Self {
        Self {
            views,
            masked: RefCell::default(),
            raw_norm: OnceCell::new(),
            literals: Rc::default(),
        }
    }

    pub fn normalized_raw(&self) -> &str {
        self.raw_norm
            .get_or_init(|| normalize_view(&self.views.raw))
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
    pub literals: Option<Rc<RefCell<SegmentLiterals>>>,
}

impl TextSegment {
    pub fn new(kind: SegmentKind, views: Views) -> Self {
        Self {
            kind,
            kinds: KindSet::default(),
            aggregate: false,
            views: Rc::new(views),
            raw_norm: String::new(),
            raw_chunks: Vec::new(),
            piece: None,
            literals: None,
        }
    }

    pub fn plain(text: &str) -> Self {
        Self::new(SegmentKind::Plain, normalize_views(text))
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

struct Segmentizer<'v> {
    buffer: String,
    current_kind: SegmentKind,
    fence_marker: &'static str,
    in_fence: bool,
    yield_segment: &'v mut dyn FnMut(TextSegment),
}

pub fn walk_text_segments(text: &str, yield_segment: &mut dyn FnMut(TextSegment)) {
    if text.trim().is_empty() {
        yield_segment(TextSegment::plain(text));
        return;
    }
    let mut state = Segmentizer {
        buffer: String::new(),
        current_kind: SegmentKind::Plain,
        fence_marker: "",
        in_fence: false,
        yield_segment,
    };
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        match next_segment_state(trimmed, state.in_fence, state.fence_marker) {
            (_, Some(marker)) => state.apply_fence_change(line, marker),
            _ if state.in_fence => state.buffer.push_str(line),
            (kind, None) => state.append_line(line, kind),
        }
    }
    state.flush(state.current_kind);
}

impl Segmentizer<'_> {
    fn flush(&mut self, kind: SegmentKind) {
        if self.buffer.is_empty() {
            return;
        }
        let content = std::mem::take(&mut self.buffer);
        let kind = if kind == SegmentKind::Plain && looks_like_config(&content) {
            SegmentKind::Config
        } else {
            kind
        };
        emit_segment_content(kind, &content, self.yield_segment);
    }

    fn apply_fence_change(&mut self, line: &str, marker: &'static str) {
        if self.in_fence && marker == self.fence_marker {
            self.buffer.push_str(line);
            self.flush(SegmentKind::Code);
            self.in_fence = false;
            self.fence_marker = "";
            self.current_kind = SegmentKind::Plain;
            return;
        }
        self.flush(self.current_kind);
        self.in_fence = true;
        self.fence_marker = marker;
        self.current_kind = SegmentKind::Code;
        self.buffer.push_str(line);
    }

    fn append_line(&mut self, line: &str, next_kind: SegmentKind) {
        if self.buffer.is_empty() {
            self.current_kind = next_kind;
        } else if next_kind != self.current_kind {
            self.flush(self.current_kind);
            self.current_kind = next_kind;
        }
        self.buffer.push_str(line);
    }
}

fn emit_segment_content(
    kind: SegmentKind,
    content: &str,
    yield_segment: &mut dyn FnMut(TextSegment),
) {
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

fn next_segment_state(
    trimmed: &str,
    in_fence: bool,
    fence_marker: &str,
) -> (SegmentKind, Option<&'static str>) {
    if let Some(marker) = fence_boundary(trimmed)
        && (!in_fence || marker == fence_marker)
    {
        return (SegmentKind::Code, Some(marker));
    }
    let quote = trimmed.trim_start_matches([' ', '\t']).starts_with('>');
    (
        if quote {
            SegmentKind::Quote
        } else {
            SegmentKind::Plain
        },
        None,
    )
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
    let mut lines = text.split('\n');
    if lines.clone().nth(1).is_none() {
        return false;
    }
    let mut total = 0_usize;
    let mut key_value = 0_usize;
    let mut distinct: Vec<&str> = Vec::with_capacity(3);
    let mut has_rulepack_keys = false;
    for line in lines.by_ref() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        total += 1;
        if let Some(key) = config_line_key(line) {
            key_value += 1;
            if distinct.len() < 3 && !distinct.iter().any(|known| known.eq_ignore_ascii_case(key)) {
                distinct.push(key);
            }
        }
        has_rulepack_keys |= ["rules:", "pattern:", "weight:"]
            .iter()
            .any(|marker| trimmed.contains(marker));
    }
    if total == 0 {
        return false;
    }
    if has_rulepack_keys {
        return true;
    }
    if distinct.len() < 3 {
        return false;
    }
    key_value >= 3 || key_value * 20 >= total * 7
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
