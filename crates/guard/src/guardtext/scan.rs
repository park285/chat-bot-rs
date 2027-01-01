use super::base64::Candidate;

pub(super) const MAX_DECODE_SCANS: usize = 256;
pub(super) const SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES: usize = 1 << 10;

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
