use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::expression::{Parser, parse_math};
use super::render::render_latex;
use crate::plaintext::unicode::contains_prose_letter;

static LATEX_COMMAND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\[A-Za-z]+").expect("latex command pattern compiles"));
static PROSE_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[A-Za-z]{3,}").expect("prose word pattern compiles"));
static LOOSE_IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[A-Za-z]{2,}_").expect("loose identifier pattern compiles"));

pub fn normalize_loose_display_math_blocks(input: &str) -> String {
    let lines: Vec<&str> = input.split('\n').collect();
    let mut output: Vec<Cow<'_, str>> = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim() != "[" {
            output.push(Cow::Borrowed(lines[index]));
            index += 1;
            continue;
        }
        let Some(offset) = lines[index + 1..]
            .iter()
            .position(|line| line.trim() == "]")
        else {
            output.extend(lines[index..].iter().copied().map(Cow::Borrowed));
            break;
        };
        let end = index + 1 + offset;
        let content = lines[index + 1..end].join("\n");
        if loose_block_math(&content) {
            output.push(Cow::Owned(format!("\\[{content}\\]")));
        } else {
            output.extend(lines[index..=end].iter().copied().map(Cow::Borrowed));
        }
        index = end + 1;
    }
    output.join("\n")
}

fn loose_block_math(content: &str) -> bool {
    looks_like_loose_latex(content)
        && !content.contains(":\\")
        && !loose_prose(content)
        && parse_math(content, 0).is_ok()
}

pub fn transform_loose_inline_latex_parens(input: &str, format: impl Fn(&str) -> String) -> String {
    let mut output = String::with_capacity(input.len());
    let mut pairs: Option<HashMap<usize, usize>> = None;
    let mut index = 0;
    while let Some(offset) = input[index..].find('(') {
        let open = index + offset;
        output.push_str(&input[index..open]);
        let close = pairs
            .get_or_insert_with(|| matching_parens(input))
            .get(&open)
            .copied();
        if let Some(close) = close {
            output.push_str(&render_parenthesized(input, open, close, &format));
            index = close + 1;
        } else {
            output.push('(');
            index = open + 1;
        }
    }
    output.push_str(&input[index..]);
    output
}

fn render_parenthesized<'a>(
    input: &'a str,
    open: usize,
    close: usize,
    format: &impl Fn(&str) -> String,
) -> Cow<'a, str> {
    let original = &input[open..=close];
    let content = &input[open + 1..close];
    if content.contains('\n') || content.contains(":\\") || !looks_like_loose_latex(content) {
        return Cow::Borrowed(original);
    }
    if loose_prose(content) {
        return Cow::Owned(format!("({})", render_loose_content(content, format)));
    }
    let rendered = render_latex(content);
    if rendered == content {
        Cow::Borrowed(original)
    } else {
        Cow::Owned(format(&format!("({rendered})")))
    }
}

fn render_loose_content(input: &str, format: &impl Fn(&str) -> String) -> String {
    if input.contains(":\\") {
        return input.to_owned();
    }
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while let Some(offset) = input[index..].find('\\') {
        let slash = index + offset;
        output.push_str(&input[index..slash]);
        let mut parser = Parser::at(input, slash);
        let Ok(value) = parser.atom(0).and_then(|value| parser.scripts(value, 0)) else {
            return input.to_owned();
        };
        if contains_prose_letter(&input[slash..parser.pos]) {
            return input.to_owned();
        }
        output.push_str(&format(&value.text));
        index = parser.pos;
    }
    output.push_str(&input[index..]);
    output
}

fn loose_prose(input: &str) -> bool {
    PROSE_WORD.is_match(&LATEX_COMMAND.replace_all(input, ""))
        || contains_prose_letter(input)
        || LOOSE_IDENTIFIER.is_match(input)
}

fn looks_like_loose_latex(input: &str) -> bool {
    input
        .as_bytes()
        .array_windows()
        .any(|[slash, letter]| *slash == b'\\' && letter.is_ascii_alphabetic())
}

fn matching_parens(input: &str) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut open = Vec::new();
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'(' => open.push(index),
            b')' => {
                if let Some(start) = open.pop() {
                    pairs.insert(start, index);
                }
            }
            _ => {}
        }
    }
    pairs
}
