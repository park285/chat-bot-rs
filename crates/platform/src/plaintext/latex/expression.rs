use std::borrow::Cow;
use std::mem;
use std::sync::LazyLock;

use regex::Regex;

use super::value::{MAX_MATH_DEPTH, MathValue, Parsed, Stacking, Traits, Unsupported, combine};
use crate::plaintext::unicode::{is_digit, is_letter};

const SPACED_OPERATORS: &str = "+-=<>≤≥≈≠×÷·∪∩∈∉⊂⊃⊆⊇";
const FRACTION_FOLLOWERS: &str = ",;:)]}|%!'‖⟩⌋⌉°′";
const OPERATOR_FOLLOWERS: &[u8] = b"(),;:)]}";

static MATH_SPACES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[ \t]+").expect("math space pattern compiles"));
static LINE_BREAK_SPACES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(" *\n *").expect("line break space pattern compiles"));

pub(super) struct Parser<'a> {
    pub(super) input: &'a str,
    pub(super) pos: usize,
    pub(super) left_depth: usize,
    pub(super) line_breaks: bool,
}

pub(super) fn parse_math(input: &str, depth: usize) -> Parsed<MathValue> {
    let stripped = strip_math_comments(input);
    let mut parser = Parser {
        input: &stripped,
        pos: 0,
        left_depth: 0,
        line_breaks: depth == 0,
    };
    let (terms, _) = parser.collect(&[], depth)?;
    let value = terms.finish()?;
    if parser.pos == parser.input.len() && parser.left_depth == 0 {
        Ok(value)
    } else {
        Err(Unsupported)
    }
}

pub(super) fn decode_at(input: &str, pos: usize) -> Option<(char, usize)> {
    if pos >= input.len() {
        return None;
    }
    Some(
        input
            .get(pos..)
            .and_then(|rest| rest.chars().next())
            .map_or((char::REPLACEMENT_CHARACTER, 1), |ch| (ch, ch.len_utf8())),
    )
}

pub(super) fn line_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(bytes.len(), |offset| from + offset)
}

impl<'a> Parser<'a> {
    pub(super) const fn at(input: &'a str, pos: usize) -> Self {
        Self {
            input,
            pos,
            left_depth: 0,
            line_breaks: false,
        }
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    pub(super) fn rest(&self) -> &'a [u8] {
        self.input.as_bytes().get(self.pos..).unwrap_or_default()
    }

    pub(super) fn current(&self) -> Option<(char, usize)> {
        decode_at(self.input, self.pos)
    }

    pub(super) fn skip_spaces(&mut self) {
        while let Some((ch, size)) = self.current()
            && ch.is_whitespace()
        {
            self.pos += size;
        }
    }

    pub(super) fn command_name(&mut self) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        &self.input[start..self.pos]
    }

    pub(super) fn sequence(&mut self, stop: u8, depth: usize) -> Parsed<MathValue> {
        self.sequence_until(&[stop], depth).map(|(value, _)| value)
    }

    pub(super) fn sequence_until(&mut self, stops: &[u8], depth: usize) -> Parsed<(MathValue, u8)> {
        match self.collect(stops, depth)? {
            (terms, Some(closed)) => Ok((terms.finish()?, closed)),
            (_, None) => Err(Unsupported),
        }
    }

    fn collect(&mut self, stops: &[u8], depth: usize) -> Parsed<Collected> {
        if depth > MAX_MATH_DEPTH {
            return Err(Unsupported);
        }
        let mut terms = Terms::default();
        while let Some(byte) = self.peek() {
            if stops.contains(&byte) {
                self.pos += 1;
                return Ok((terms, Some(byte)));
            }
            if let Some((ch, size)) = self.current()
                && ch.is_whitespace()
            {
                terms.output.push(' ');
                self.pos += size;
                continue;
            }
            let atom = self.atom(depth)?;
            let atom = if atom.infix.is_none() {
                self.scripts(atom, depth)?
            } else {
                atom
            };
            terms.add(atom)?;
        }
        Ok((terms, None))
    }

    pub(super) fn atom(&mut self, depth: usize) -> Parsed<MathValue> {
        if depth > MAX_MATH_DEPTH {
            return Err(Unsupported);
        }
        let (ch, size) = self.current().ok_or(Unsupported)?;
        self.pos += size;
        match ch {
            '\\' => self.command(depth),
            '(' | '[' => self.bracketed(ch, depth),
            '{' => self.group(depth),
            '}' | '^' | '_' | '$' | '#' | '\0' => Err(Unsupported),
            '&' => Ok(MathValue::default()),
            '~' => Ok(MathValue::blank(" ")),
            ':' if self.peek() == Some(b'=') => {
                self.pos += 1;
                Ok(MathValue {
                    text: " := ".to_owned(),
                    traits: Traits::COMPOUND,
                    ..MathValue::default()
                })
            }
            _ => Ok(self.symbol_atom(ch, size)),
        }
    }

    fn symbol_atom(&mut self, ch: char, size: usize) -> MathValue {
        let text = if ch.is_ascii_digit() {
            self.number(self.pos - size).to_owned()
        } else {
            ch.to_string()
        };
        if SPACED_OPERATORS.contains(ch) {
            MathValue::spaced(&text)
        } else {
            MathValue::atom(text)
        }
    }

    fn number(&mut self, start: usize) -> &'a str {
        while self
            .peek()
            .is_some_and(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            self.pos += 1;
        }
        &self.input[start..self.pos]
    }

    fn bracketed(&mut self, open: char, depth: usize) -> Parsed<MathValue> {
        let (value, closed) = self.sequence_until(b")]", depth + 1)?;
        Ok(MathValue::traited(
            format!("{open}{}{}", value.text, char::from(closed)),
            value.traits.without(Traits::COMPOUND | Traits::FRACTION),
        ))
    }

    fn group(&mut self, depth: usize) -> Parsed<MathValue> {
        let mut value = self.sequence(b'}', depth + 1)?;
        if value.atoms > 1 || value.is(Traits::COMPOUND) {
            value.text = format!("({})", value.text);
        }
        value.atoms = 1;
        Ok(value)
    }

    pub(super) fn argument(&mut self, depth: usize) -> Parsed<MathValue> {
        self.skip_spaces();
        match self.peek() {
            None => Err(Unsupported),
            Some(b'{') => {
                self.pos += 1;
                self.sequence(b'}', depth + 1)
            }
            Some(digit) if digit.is_ascii_digit() => {
                self.pos += 1;
                Ok(MathValue::atom(char::from(digit).to_string()))
            }
            Some(_) => self.atom(depth + 1),
        }
    }

    pub(super) fn raw_group(&mut self) -> Parsed<&'a str> {
        self.skip_spaces();
        if self.peek() != Some(b'{') {
            return Err(Unsupported);
        }
        self.pos += 1;
        let start = self.pos;
        let mut depth = 1;
        while let Some(byte) = self.peek() {
            self.pos += 1;
            match byte {
                b'\\' if self.pos < self.input.len() => self.pos += 1,
                b'{' if depth == MAX_MATH_DEPTH => return Err(Unsupported),
                b'{' => depth += 1,
                b'}' if depth == 1 => return Ok(&self.input[start..self.pos - 1]),
                b'}' => depth -= 1,
                _ => {}
            }
        }
        Err(Unsupported)
    }
}

type Collected = (Terms, Option<u8>);

#[derive(Default)]
struct Terms {
    output: String,
    left: MathValue,
    infix: Option<Stacking>,
    value: MathValue,
    previous: MathValue,
}

impl Terms {
    fn add(&mut self, mut atom: MathValue) -> Parsed<()> {
        if let Some(stacking) = atom.infix {
            return self.split(stacking);
        }
        if sign_atom(&atom) && self.previous.atoms == 0 {
            let sign = atom.text.trim().to_owned();
            atom.text = sign;
        }
        self.output.push_str(atom_separator(&self.previous, &atom));
        self.output.push_str(&atom.text);
        self.value.atoms += atom.atoms;
        self.value.traits =
            self.value.traits | atom.traits.only(Traits::COMPOUND | Traits::TEXT_MODE);
        if !atom.text.is_empty() {
            self.previous = atom;
        }
        Ok(())
    }

    fn split(&mut self, stacking: Stacking) -> Parsed<()> {
        if self.infix.is_some() {
            return Err(Unsupported);
        }
        self.left = mem::take(&mut self.value);
        self.left.text = normalize_math_spaces(&self.output);
        self.infix = Some(stacking);
        self.output.clear();
        self.previous = MathValue::default();
        Ok(())
    }

    fn finish(mut self) -> Parsed<MathValue> {
        self.value.text = normalize_math_spaces(&self.output);
        match self.infix {
            None => Ok(self.value),
            Some(stacking) => combine(stacking, &self.left, &self.value),
        }
    }
}

fn sign_atom(value: &MathValue) -> bool {
    matches!(value.text.trim(), "-" | "+" | "±" | "∓")
        && value.is(Traits::COMPOUND)
        && value.atoms == 0
}

pub(super) fn collapse_math_spaces(value: &str) -> Cow<'_, str> {
    MATH_SPACES.replace_all(value, " ")
}

fn normalize_math_spaces(value: &str) -> String {
    LINE_BREAK_SPACES
        .replace_all(&collapse_math_spaces(value), "\n")
        .trim()
        .to_owned()
}

fn atom_separator(previous: &MathValue, current: &MathValue) -> &'static str {
    if let Some(separator) = fraction_separator(previous, current) {
        return separator;
    }
    if previous.is(Traits::RADICAL)
        && current.atoms > 0
        && current
            .text
            .chars()
            .next()
            .is_some_and(|first| is_letter(first) || is_digit(first))
    {
        return " · ";
    }
    if previous.is(Traits::OPERATOR)
        && current.atoms > 0
        && current
            .text
            .as_bytes()
            .first()
            .is_some_and(|first| !OPERATOR_FOLLOWERS.contains(first))
    {
        return " ";
    }
    if current.is(Traits::OPERATOR) && previous.atoms > 0 && !previous.text.ends_with('(') {
        return " ";
    }
    ""
}

fn fraction_separator(previous: &MathValue, current: &MathValue) -> Option<&'static str> {
    if current.text.is_empty() {
        return None;
    }
    if previous.is(Traits::FRACTION)
        && current.atoms > 0
        && !current
            .text
            .starts_with(|first| FRACTION_FOLLOWERS.contains(first))
    {
        return Some(" · ");
    }
    let after_digit = previous
        .text
        .as_bytes()
        .last()
        .is_some_and(u8::is_ascii_digit);
    (current.is(Traits::FRACTION) && after_digit).then_some(" ")
}

pub(super) fn strip_math_comments(input: &str) -> Cow<'_, str> {
    if !input.contains('%') {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let (mut copied, mut index, mut control_word) = (0, 0, false);
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => (index, control_word) = escape_end(bytes, index),
            b'%' if percent_is_literal(input, index, "") => {
                control_word = false;
                index += 1;
            }
            b'%' => {
                output.push_str(&input[copied..index]);
                let newline = line_end(bytes, index);
                if control_word && bytes.get(newline + 1).is_some_and(u8::is_ascii_alphabetic) {
                    output.push(' ');
                    control_word = false;
                }
                index = newline + 1;
                copied = index.min(bytes.len());
            }
            _ => {
                control_word = false;
                index += 1;
            }
        }
    }
    output.push_str(&input[copied..]);
    Cow::Owned(output)
}

fn escape_end(bytes: &[u8], slash: usize) -> (usize, bool) {
    let control_word = bytes.get(slash + 1).is_some_and(u8::is_ascii_alphabetic);
    let mut index = (slash + 2).min(bytes.len());
    while control_word && bytes.get(index).is_some_and(u8::is_ascii_alphabetic) {
        index += 1;
    }
    (index, control_word)
}

pub fn percent_is_literal(input: &str, index: usize, close_marker: &str) -> bool {
    let after_digit = index > 0
        && input
            .as_bytes()
            .get(index - 1)
            .is_some_and(u8::is_ascii_digit);
    let Some(rest) = input.get(index + 1..).filter(|_| after_digit) else {
        return false;
    };
    let line = rest.split_once('\n').map_or(rest, |(line, _)| line);
    line.trim().is_empty() || (!close_marker.is_empty() && line.contains(close_marker))
}
