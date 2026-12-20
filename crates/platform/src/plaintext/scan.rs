use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::latex::{environment_ends, normalize_loose_display_math_blocks, percent_is_literal};
use super::unicode::{is_digit, is_letter};

const NON_CURRENCY_OPERATORS: [char; 10] = ['\\', '^', '_', '=', '+', '-', '*', '/', '<', '>'];

static CURRENCY_PROSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z]{2,}|[^\x00-\x7F\p{Greek}\p{P}\p{S}\p{N}]")
        .expect("currency prose pattern compiles")
});

#[derive(Clone, Copy)]
enum Delimiter {
    DisplayDollars,
    DisplayBracket,
    InlineParen,
    Dollar,
}

impl Delimiter {
    const ALL: [Self; 4] = [
        Self::DisplayDollars,
        Self::DisplayBracket,
        Self::InlineParen,
        Self::Dollar,
    ];

    const fn markers(self) -> (&'static str, &'static str) {
        match self {
            Self::DisplayDollars => ("$$", "$$"),
            Self::DisplayBracket => ("\\[", "\\]"),
            Self::InlineParen => ("\\(", "\\)"),
            Self::Dollar => ("$", "$"),
        }
    }

    const fn display(self) -> bool {
        matches!(self, Self::DisplayDollars | Self::DisplayBracket)
    }

    fn at(tail: &[u8]) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|delimiter| tail.starts_with(delimiter.markers().0.as_bytes()))
    }
}

pub(super) struct MathScan<'a> {
    input: &'a str,
    braces: HashMap<usize, usize>,
    percents: Option<Vec<usize>>,
    environments: Option<HashMap<usize, usize>>,
}

impl<'a> MathScan<'a> {
    pub(super) fn new(input: &'a str) -> Self {
        Self {
            input,
            braces: brace_pairs(input.as_bytes()),
            percents: percent_counts(input),
            environments: None,
        }
    }

    pub(super) fn expression_end(&mut self, start: usize) -> Option<(usize, bool)> {
        let tail = &self.input.as_bytes()[start..];
        if tail.starts_with(b"\\begin{") {
            let input = self.input;
            let ends = self
                .environments
                .get_or_insert_with(|| environment_ends(input));
            return ends.get(&start).map(|&end| (end, false));
        }
        match Delimiter::at(tail)? {
            Delimiter::Dollar => {
                let end = self.dollar_end(start)?;
                (!currency_math_candidate(&self.input[start + 1..end])).then_some((end + 1, false))
            }
            delimiter => {
                let (open, close) = delimiter.markers();
                let end = self.delimiter_end(start + open.len(), open, close)?;
                Some((end + close.len(), delimiter.display()))
            }
        }
    }

    fn delimiter_end(&self, start: usize, open: &str, close: &str) -> Option<usize> {
        let bytes = self.input.as_bytes();
        let mut depth = 0;
        let mut index = start;
        while index < bytes.len() {
            if depth == 0
                && let Some(closed) = boundary(&bytes[index..], open, close)
            {
                return closed.then_some(index);
            }
            index = self.step(index, &mut depth, close)? + 1;
        }
        None
    }

    fn dollar_end(&self, start: usize) -> Option<usize> {
        let body_start = start + 1;
        if self.input[body_start..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
        {
            return None;
        }
        let bytes = self.input.as_bytes();
        let mut depth = 0;
        let mut index = body_start;
        while index < bytes.len() {
            if depth == 0 && bytes[index] == b'$' {
                return dollar_closes(self.input, body_start, index).then_some(index);
            }
            index = self.step(index, &mut depth, "$")? + 1;
        }
        None
    }

    fn step(&self, index: usize, depth: &mut isize, close: &str) -> Option<usize> {
        match self.input.as_bytes()[index] {
            b'\\' => Some(index + 1),
            b'{' => {
                let &end = self.braces.get(&index)?;
                if !self.percent_between(index, end) {
                    return Some(end);
                }
                *depth += 1;
                Some(index)
            }
            b'}' => {
                *depth -= 1;
                (*depth >= 0).then_some(index)
            }
            b'\n' => (!blank_line_at(self.input.as_bytes(), index + 1)).then_some(index),
            b'%' => Some(self.percent_step(index, close)),
            _ => Some(index),
        }
    }

    fn percent_between(&self, start: usize, end: usize) -> bool {
        self.percents
            .as_ref()
            .is_some_and(|counts| counts[end] > counts[start])
    }

    fn percent_step(&self, index: usize, close: &str) -> usize {
        if percent_is_literal(self.input, index, close) {
            return index;
        }
        let bytes = self.input.as_bytes();
        bytes[index..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(bytes.len(), |offset| index + offset - 1)
    }
}

fn boundary(tail: &[u8], open: &str, close: &str) -> Option<bool> {
    if tail.starts_with(close.as_bytes()) {
        return Some(true);
    }
    (open != close && tail.starts_with(open.as_bytes())).then_some(false)
}

fn brace_pairs(bytes: &[u8]) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut open = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'{' => open.push(index),
            b'}' => pairs.extend(open.pop().map(|start| (start, index))),
            _ => {}
        }
        index += 1;
    }
    pairs
}

fn percent_counts(input: &str) -> Option<Vec<usize>> {
    input.contains('%').then(|| {
        let mut total = 0;
        let mut counts = Vec::with_capacity(input.len() + 1);
        counts.push(0);
        for byte in input.bytes() {
            total += usize::from(byte == b'%');
            counts.push(total);
        }
        counts
    })
}

fn dollar_closes(input: &str, body_start: usize, end: usize) -> bool {
    let Some(next) = input[end + 1..].chars().next() else {
        return true;
    };
    if !is_letter(next) && !is_digit(next) && !matches!(next, '\\' | '{' | '(') {
        return true;
    }
    if matches!(input.as_bytes()[end - 1], b' ' | b'\t' | b'\n') {
        return false;
    }
    !next.is_ascii_digit() || !starts_amount(&input[body_start..end])
}

fn blank_line_at(bytes: &[u8], start: usize) -> bool {
    let rest = bytes.get(start..).unwrap_or_default();
    rest.iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r'))
        == Some(&b'\n')
}

fn starts_amount(input: &str) -> bool {
    match input.trim_start_matches([' ', '\t']).as_bytes() {
        [first, ..] if first.is_ascii_digit() => true,
        [b'.', second, ..] => second.is_ascii_digit(),
        _ => false,
    }
}

fn currency_math_candidate(body: &str) -> bool {
    starts_amount(body) && !body.contains(NON_CURRENCY_OPERATORS) && CURRENCY_PROSE.is_match(body)
}

pub(super) fn loose_display_at(input: &str, start: usize) -> Option<(usize, String)> {
    let bytes = input.as_bytes();
    if bytes[start] != b'[' || !opens_line(bytes, start) {
        return None;
    }
    let newline = bytes[start..].iter().position(|&byte| byte == b'\n')?;
    if input[start..start + newline].trim() != "[" {
        return None;
    }
    let mut at = start + newline + 1;
    while at < bytes.len() {
        let end = bytes[at..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset);
        match input[at..end].trim() {
            "]" => return Some((end, normalize_loose_display_math_blocks(&input[start..end]))),
            "" | "[" => return None,
            _ => at = end + 1,
        }
    }
    None
}

const fn opens_line(bytes: &[u8], start: usize) -> bool {
    let mut line_start = start;
    while line_start > 0 && start - line_start < 4 && matches!(bytes[line_start - 1], b' ' | b'\t')
    {
        line_start -= 1;
    }
    line_start == 0 || bytes[line_start - 1] == b'\n'
}
