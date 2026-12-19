use std::sync::LazyLock;

use regex::Regex;

use super::bounds::environment_closing;
use super::expression::{Parser, parse_math};
use super::value::{MathValue, Parsed, Traits, Unsupported, grouped_fraction};

pub(super) const ROW_SEPARATOR: &str = "\\\\";
const CELL_SEPARATOR: &str = "&";
const POSITIONED: [&str; 4] = ["aligned", "gathered", "alignedat", "array"];
const PLAIN: [&str; 12] = [
    "align",
    "align*",
    "gather",
    "gather*",
    "cases",
    "split",
    "equation",
    "equation*",
    "multline",
    "multline*",
    "alignat",
    "alignat*",
];
const SIGNED_ROWS: [&str; 6] = [
    "align",
    "aligned",
    "alignat",
    "alignedat",
    "split",
    "multline",
];
const PAIRED_ROWS: [&str; 4] = ["align", "aligned", "alignat", "alignedat"];

static ROW_DIMENSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)[\t\n\f\r ]*(?:pt|pc|in|bp|cm|mm|dd|cc|sp|em|ex)$",
    )
    .expect("row dimension pattern compiles")
});

pub(super) fn is_row_dimension(option: &str) -> bool {
    ROW_DIMENSION.is_match(option)
}

fn matrix_delimiters(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "pmatrix" => Some(("( ", " )")),
        "bmatrix" => Some(("[ ", " ]")),
        "Bmatrix" => Some(("{ ", " }")),
        "vmatrix" => Some(("| ", " |")),
        "Vmatrix" => Some(("‖ ", " ‖")),
        "matrix" | "smallmatrix" | "array" => Some(("", "")),
        _ => None,
    }
}

impl Parser<'_> {
    pub(super) fn environment(&mut self, depth: usize) -> Parsed<MathValue> {
        let name = self.raw_group()?;
        let columns = self.environment_columns(name)?;
        let input = self.input;
        let rest = &input[self.pos..];
        let (end, after) = environment_closing(rest, name)?;
        self.pos += after;
        let body = &rest[..end];
        if matches!(name, "equation" | "equation*") {
            return parse_math(body, depth + 1);
        }
        let rendered = split_math_parts(body, ROW_SEPARATOR, name == "array")?
            .into_iter()
            .filter(|row| !row.trim().is_empty())
            .map(|row| render_row(name, row, columns, depth))
            .collect::<Parsed<Vec<_>>>()?;
        Ok(frame(name, &rendered))
    }

    fn environment_columns(&mut self, name: &str) -> Parsed<usize> {
        if POSITIONED.contains(&name) {
            self.optional_position(b"tbc")?;
        } else if !PLAIN.contains(&name) && matrix_delimiters(name).is_none() {
            return Err(Unsupported);
        }
        match name {
            "gather" | "gather*" | "gathered" | "multline" | "multline*" => Ok(1),
            "cases" | "split" => Ok(2),
            "alignat" | "alignat*" | "alignedat" => self.alignment_columns(),
            "array" => self.array_columns(),
            _ => Ok(0),
        }
    }

    fn alignment_columns(&mut self) -> Parsed<usize> {
        let pairs: usize = self.raw_group()?.trim().parse().map_err(|_| Unsupported)?;
        if pairs == 0 || pairs > self.input.len() / 2 {
            return Err(Unsupported);
        }
        Ok(pairs * 2)
    }

    fn array_columns(&mut self) -> Parsed<usize> {
        let mut columns = 0;
        for ch in self.raw_group()?.chars() {
            match ch {
                'l' | 'c' | 'r' => columns += 1,
                ' ' | '\t' | '\n' | '\r' => {}
                _ => return Err(Unsupported),
            }
        }
        if columns == 0 {
            Err(Unsupported)
        } else {
            Ok(columns)
        }
    }

    pub(super) fn optional_position(&mut self, allowed: &[u8]) -> Parsed<()> {
        self.skip_spaces();
        if self.peek() != Some(b'[') {
            return Ok(());
        }
        match self.rest() {
            [_, position, b']', ..] if allowed.contains(position) => {
                self.pos += 3;
                Ok(())
            }
            _ => Err(Unsupported),
        }
    }
}

fn frame(name: &str, rows: &[String]) -> MathValue {
    if let Some((open, close)) = matrix_delimiters(name) {
        let traits = if open.is_empty() && rows.len() > 1 {
            Traits::COMPOUND
        } else {
            Traits::NONE
        };
        return MathValue::traited(format!("{open}{}{close}", rows.join("; ")), traits);
    }
    let title = name.strip_suffix('*').unwrap_or(name);
    MathValue::atom(format!(
        "┌─ {title} ─────\n\n\n{}\n└────────────",
        rows.join("\n")
    ))
}

fn render_row(name: &str, row: &str, columns: usize, depth: usize) -> Parsed<String> {
    let cells = split_math_parts(row, CELL_SEPARATOR, false)?;
    if columns > 0 && cells.len() > columns {
        return Err(Unsupported);
    }
    let matrix = matrix_delimiters(name).is_some();
    let mut values = Vec::with_capacity(cells.len());
    let mut condition_is_text = false;
    for cell in cells {
        let value = parse_math(cell.trim(), depth + 1)?;
        condition_is_text = value.is(Traits::TEXT_MODE);
        values.push(if matrix {
            grouped_fraction(&value)
        } else {
            value.text
        });
    }
    if matrix {
        return Ok(format!("({})", values.join(", ")));
    }
    layout_row(name, values, condition_is_text)
}

fn layout_row(name: &str, mut values: Vec<String>, condition_is_text: bool) -> Parsed<String> {
    if name == "cases" && values.len() > 1 {
        return case_row(&values, condition_is_text);
    }
    let base = name.strip_suffix('*').unwrap_or(name);
    if SIGNED_ROWS.contains(&base)
        && let Some(first) = values.first_mut()
    {
        *first = spaced_leading_sign(first);
    }
    if PAIRED_ROWS.contains(&base) {
        let pairs: Vec<String> = values.chunks(2).map(|pair| pair.join(" ")).collect();
        return Ok(format!("│ {}", pairs.join(" ; ")));
    }
    Ok(format!("│ {}", values.join(" ")))
}

fn case_row(values: &[String], condition_is_text: bool) -> Parsed<String> {
    let [value, condition] = values else {
        return Err(Unsupported);
    };
    let condition = condition.trim();
    if condition_is_text || condition == "otherwise" {
        return Ok(format!("│ {value} {condition}"));
    }
    Ok(format!(
        "│ {value} if {}",
        condition.strip_prefix("if ").unwrap_or(condition)
    ))
}

fn spaced_leading_sign(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(sign @ ('+' | '-' | '±' | '∓'))
            if !chars.as_str().is_empty() && !chars.as_str().starts_with(' ') =>
        {
            format!("{sign} {}", chars.as_str())
        }
        _ => value.to_owned(),
    }
}

#[derive(Default)]
struct Nesting {
    braces: isize,
    environments: isize,
}

impl Nesting {
    const fn top_level(&self) -> bool {
        self.braces == 0 && self.environments == 0
    }

    fn step(&mut self, bytes: &[u8], index: usize) -> usize {
        match bytes[index] {
            b'\\' => {
                let tail = &bytes[index..];
                if tail.starts_with(b"\\begin{") {
                    self.environments += 1;
                }
                if tail.starts_with(b"\\end{") {
                    self.environments -= 1;
                }
                2
            }
            b'{' => {
                self.braces += 1;
                1
            }
            b'}' => {
                self.braces -= 1;
                1
            }
            _ => 1,
        }
    }
}

pub(super) fn split_math_parts<'a>(
    input: &'a str,
    separator: &str,
    array_spaces: bool,
) -> Parsed<Vec<&'a str>> {
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut nesting = Nesting::default();
    let (mut start, mut index) = (0, 0);
    while index < bytes.len() {
        if nesting.top_level() && bytes[index..].starts_with(separator.as_bytes()) {
            parts.push(&input[start..index]);
            start = index + separator.len();
            if separator == ROW_SEPARATOR {
                start = math_row_start(input, start, array_spaces)?;
            }
            index = start;
            continue;
        }
        index += nesting.step(bytes, index);
    }
    parts.push(&input[start..]);
    Ok(parts)
}

fn math_row_start(input: &str, start: usize, array_spaces: bool) -> Parsed<usize> {
    let mut parser = Parser::at(input, start);
    if array_spaces {
        parser.skip_spaces();
    }
    if parser.peek() == Some(b'*') {
        parser.pos += 1;
    }
    if array_spaces {
        parser.skip_spaces();
    }
    let start = parser.pos;
    if parser.peek() != Some(b'[') {
        return Ok(start);
    }
    let option = &input[start + 1..];
    let close = option.find(']').ok_or(Unsupported)?;
    if !is_row_dimension(option[..close].trim()) {
        return Err(Unsupported);
    }
    Ok(start + close + 2)
}
