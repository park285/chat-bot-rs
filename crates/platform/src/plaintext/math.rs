use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use kakaoformat::{code_ranges, escape_markdown};
use regex::Regex;

use super::latex::{render_latex, transform_loose_inline_latex_parens};
use super::links::link_destinations;
use super::scan::{MathScan, loose_display_at};
use super::unicode::contains_hangul;

const CITATION_CHARACTERS: &str = "0123456789, -–";

static LITERAL_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https?://[^\t\n\f\r <>]+").expect("literal URL pattern compiles")
});
static REFERENCE_DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]{0,3}\[[^\]\n]+\]:[^\n]*")
        .expect("reference definition pattern compiles")
});

pub fn render_math_markdown(input: &str) -> String {
    if input.contains('\0') {
        return input.to_owned();
    }
    MathMarkdown {
        input,
        protected: protected_ranges(input),
        scan: MathScan::new(input),
        output: String::with_capacity(input.len()),
        plain_start: 0,
    }
    .render()
}

type Segment<'a> = (usize, Cow<'a, str>);

struct MathMarkdown<'a> {
    input: &'a str,
    protected: HashMap<usize, usize>,
    scan: MathScan<'a>,
    output: String,
    plain_start: usize,
}

impl<'a> MathMarkdown<'a> {
    fn render(mut self) -> String {
        let bytes = self.input.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if let Some((end, segment)) = self.segment_at(index) {
                self.flush(index);
                self.output.push_str(&segment);
                self.plain_start = end;
                index = end;
            } else if bytes[index] == b'\\' && matches!(bytes.get(index + 1), Some(b'\\' | b'$')) {
                index += 2;
            } else {
                index += 1;
            }
        }
        self.flush(bytes.len());
        self.output
    }

    fn segment_at(&mut self, index: usize) -> Option<Segment<'a>> {
        let input = self.input;
        if let Some(&end) = self.protected.get(&index) {
            return Some((end, Cow::Borrowed(&input[index..end])));
        }
        if let Some((end, display)) = self.scan.expression_end(index) {
            return Some((
                end,
                Cow::Owned(format_delimited_math(input, index, end, display)),
            ));
        }
        let (end, normalized) = loose_display_at(input, index)?;
        let original = &input[index..end];
        if normalized == original {
            return Some((end, Cow::Borrowed(original)));
        }
        Some((end, Cow::Owned(format_math_expression(&normalized, true))))
    }

    fn flush(&mut self, end: usize) {
        let plain = &self.input[self.plain_start..end];
        self.output
            .push_str(&transform_loose_inline_latex_parens(plain, escape_markdown));
    }
}

fn protected_ranges(input: &str) -> HashMap<usize, usize> {
    let codes = code_ranges(input)
        .into_iter()
        .map(|code| (code.start, code.end));
    let literals = LITERAL_URL
        .find_iter(input)
        .chain(REFERENCE_DEFINITION.find_iter(input))
        .map(|found| (found.start(), found.end()));
    let mut ranges = HashMap::new();
    for (start, end) in codes.chain(link_destinations(input)).chain(literals) {
        if start < end {
            let longest = ranges.entry(start).or_insert(end);
            *longest = (*longest).max(end);
        }
    }
    ranges
}

fn format_delimited_math(input: &str, start: usize, end: usize, display: bool) -> String {
    let original = &input[start..end];
    if let Some(literal) = escaped_bracket_text(input, start, original) {
        return escape_markdown(&literal);
    }
    format_math_expression(original, display && own_line(input, start, end))
}

fn own_line(input: &str, start: usize, end: usize) -> bool {
    let line_start = input[..start].rfind('\n').map_or(0, |offset| offset + 1);
    let line_end = input[end..]
        .find('\n')
        .map_or(input.len(), |offset| end + offset);
    input[line_start..start].trim().is_empty() && input[end..line_end].trim().is_empty()
}

fn escaped_bracket_text(input: &str, start: usize, original: &str) -> Option<String> {
    let (open, close) = if original.starts_with("\\(") {
        ('(', ')')
    } else if original.starts_with("\\[") {
        ('[', ']')
    } else {
        return None;
    };
    let body = &original[2..original.len() - 2];
    if body.trim().is_empty() || body.contains(['\\', '^', '_', '{', '}']) {
        return None;
    }
    let attached = start > 0 && input.as_bytes()[start - 1].is_ascii_alphanumeric();
    let citation = open == '['
        && body
            .trim_matches(|ch| CITATION_CHARACTERS.contains(ch))
            .is_empty()
        && !own_line(input, start, start + original.len());
    (attached || citation || contains_hangul(body)).then(|| format!("{open}{body}{close}"))
}

fn format_math_expression(input: &str, display: bool) -> String {
    let rendered = render_latex(input);
    if display && rendered != input {
        format!("\n{}\n", escape_markdown(&rendered))
    } else {
        escape_markdown(&rendered)
    }
}
