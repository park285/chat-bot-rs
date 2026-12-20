use super::environments::{ROW_SEPARATOR, split_math_parts};
use super::expression::{Parser, collapse_math_spaces, parse_math};
use super::scripts::{Script, render_script};
use super::symbols::{negated_relation, subscript};
use super::value::{MathValue, Parsed, Traits, Unsupported};
use crate::plaintext::unicode::{is_digit, is_letter};

const PER_CHAR_DECORATIONS: [&str; 4] = ["overline", "bar", "underline", "cancel"];
const CHEMISTRY_ARROWS: [(&str, &str); 4] =
    [("<=>", " ⇌ "), ("<->", " ↔ "), ("->", " → "), ("<-", " ← ")];

impl Parser<'_> {
    pub(super) fn decoration(&mut self, name: &str, mark: &str, depth: usize) -> Parsed<MathValue> {
        let mut value = self.argument(depth)?;
        let compound = value.is(Traits::COMPOUND);
        if value.text.chars().count() == 1 && !compound {
            value.text.push_str(mark);
        } else if PER_CHAR_DECORATIONS.contains(&name) && !compound && letter_run(&value.text) {
            value.text = mark_each_char(&value.text, mark);
            value.atoms = 1;
            value.traits = value.traits.without(Traits::FRACTION);
        } else {
            value.text = format!("{}({})", decoration_name(name), value.text);
            value.atoms = 1;
            value.traits = value.traits.without(Traits::COMPOUND | Traits::FRACTION);
        }
        Ok(value)
    }

    pub(super) fn ignored_group(&mut self, name: &str) -> Parsed<MathValue> {
        if self.peek() == Some(b'*') && !matches!(name, "label" | "color") {
            self.pos += 1;
        }
        let raw = self.raw_group()?;
        Ok(match name {
            "hspace" => MathValue::blank(" "),
            "tag" => MathValue::blank(format!(" ({})", raw.trim())),
            _ => MathValue::default(),
        })
    }

    pub(super) fn negated(&mut self, depth: usize) -> Parsed<MathValue> {
        self.skip_spaces();
        let operand = self.atom(depth + 1)?;
        let operand = operand.text.trim();
        let negated = match negated_relation(operand) {
            Some(negated) => negated.to_owned(),
            None if operand.chars().count() == 1 => format!("{operand}\u{338}"),
            None => return Err(Unsupported),
        };
        Ok(MathValue::spaced(&negated))
    }

    pub(super) fn stacked(&mut self, script: Script, depth: usize) -> Parsed<MathValue> {
        let note = self.argument(depth)?;
        let base = self.argument(depth)?;
        let trimmed = base.text.trim();
        if trimmed.is_empty() {
            return Err(Unsupported);
        }
        let text = format!("{trimmed}{}", render_script(&note.text, script));
        if base.is(Traits::COMPOUND) && base.atoms == 0 {
            Ok(MathValue::spaced(&text))
        } else {
            Ok(MathValue::atom(text))
        }
    }

    pub(super) fn substack(&mut self, depth: usize) -> Parsed<MathValue> {
        let raw = self.raw_group()?;
        let parts = split_math_parts(raw, ROW_SEPARATOR, false)?
            .into_iter()
            .map(str::trim)
            .filter(|row| !row.is_empty())
            .map(|row| parse_math(row, depth + 1).map(|value| value.text))
            .collect::<Parsed<Vec<_>>>()?;
        if parts.is_empty() {
            return Err(Unsupported);
        }
        let traits = if parts.len() > 1 {
            Traits::COMPOUND
        } else {
            Traits::NONE
        };
        Ok(MathValue::traited(parts.join(", "), traits))
    }

    pub(super) fn extensible_arrow(&mut self, arrow: &str, depth: usize) -> Parsed<MathValue> {
        self.skip_spaces();
        let mut below = String::new();
        if self.peek() == Some(b'[') {
            self.pos += 1;
            let label = self.sequence(b']', depth + 1)?;
            if !label.text.is_empty() {
                below = render_script(&label.text, Script::Sub);
            }
        }
        let above = self.argument(depth)?;
        let above = if above.text.is_empty() {
            String::new()
        } else {
            render_script(&above.text, Script::Super)
        };
        Ok(MathValue::spaced(&format!("{arrow}{above}{below}")))
    }
}

fn decoration_name(name: &str) -> &str {
    match name {
        "overrightarrow" => "vec",
        "overleftarrow" => "vec←",
        _ => name,
    }
}

fn letter_run(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|ch| is_letter(ch) || is_digit(ch))
}

fn mark_each_char(value: &str, mark: &str) -> String {
    let mut output = String::with_capacity(value.len() * (mark.len() + 1));
    for ch in value.chars() {
        output.push(ch);
        output.push_str(mark);
    }
    output
}

pub(super) fn chemistry_value(raw: &str) -> MathValue {
    MathValue::traited(render_chemistry(raw), Traits::TEXT_MODE)
}

fn render_chemistry(input: &str) -> String {
    let text = CHEMISTRY_ARROWS
        .into_iter()
        .fold(input.to_owned(), |text, (from, to)| text.replace(from, to));
    let mut output = String::with_capacity(text.len());
    let (mut index, mut lowered, mut previous) = (0, false, ' ');
    while let Some(ch) = text[index..].chars().next() {
        if ch == '^' {
            let (charge, next) = chemistry_charge(&text, index + 1);
            output.push_str(&render_script(charge, Script::Super));
            (index, lowered, previous) = (next, false, ch);
            continue;
        }
        lowered = ch.is_ascii_digit()
            && (lowered || is_letter(previous) || matches!(previous, ')' | ']'));
        output.push(if lowered {
            subscript(ch).unwrap_or(ch)
        } else {
            ch
        });
        previous = ch;
        index += ch.len_utf8();
    }
    collapse_math_spaces(&output).trim().to_owned()
}

fn chemistry_charge(input: &str, start: usize) -> (&str, usize) {
    let bytes = input.as_bytes();
    if bytes.get(start) == Some(&b'{')
        && let Some(close) = bytes[start..].iter().position(|&byte| byte == b'}')
    {
        return (&input[start + 1..start + close], start + close + 1);
    }
    let end = bytes[start..]
        .iter()
        .position(|byte| !b"0123456789+-".contains(byte))
        .map_or(bytes.len(), |offset| start + offset);
    (&input[start..end], end)
}
