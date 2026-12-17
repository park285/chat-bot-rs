use super::annotations::chemistry_value;
use super::environments::is_row_dimension;
use super::expression::Parser;
use super::fonts::{Font, map_font};
use super::scripts::Script;
use super::symbols::{decoration, named, relation, symbol};
use super::text::TEXT_COMMANDS;
use super::value::{MAX_MATH_DEPTH, MathValue, Parsed, Stacking, Traits, Unsupported, combine};

const DELIMITER_GLYPHS: &str = "|‖{}()[]⟨⟩⌊⌋⌈⌉";
const SIZED_DELIMITERS: [&str; 16] = [
    "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl",
    "Biggr", "bigm", "Bigm", "biggm", "Biggm",
];

impl Parser<'_> {
    pub(super) fn command(&mut self, depth: usize) -> Parsed<MathValue> {
        if depth > MAX_MATH_DEPTH {
            return Err(Unsupported);
        }
        let name = self.command_name();
        if name.is_empty() {
            return self.escaped_symbol();
        }
        if let Some(glyph) = relation(name) {
            return Ok(MathValue::spaced(glyph));
        }
        if let Some(glyph) = symbol(name) {
            return Ok(MathValue::atom(glyph));
        }
        if let Some(value) = named(name) {
            return Ok(value.value());
        }
        self.layout(name, depth)
            .or_else(|| self.styled(name, depth))
            .or_else(|| self.annotation(name, depth))
            .unwrap_or_else(|| self.decorated(name, depth))
    }

    fn layout(&mut self, name: &str, depth: usize) -> Option<Parsed<MathValue>> {
        Some(match name {
            "frac" | "dfrac" | "tfrac" => self.fraction(Stacking::Ratio, depth),
            "binom" | "dbinom" | "tbinom" => self.fraction(Stacking::Binomial, depth),
            "cfrac" => self
                .optional_position(b"lr")
                .and_then(|()| self.fraction(Stacking::Ratio, depth)),
            "over" => Ok(MathValue::infix(Stacking::Ratio)),
            "choose" => Ok(MathValue::infix(Stacking::Binomial)),
            "sqrt" => self.sqrt(depth),
            "left" => self.paired_delimiter(true),
            "right" => self.paired_delimiter(false),
            "begin" => self.environment(depth),
            "not" => self.negated(depth),
            sized if SIZED_DELIMITERS.contains(&sized) => self.delimiter(),
            _ => return None,
        })
    }

    fn styled(&mut self, name: &str, depth: usize) -> Option<Parsed<MathValue>> {
        Some(match name {
            text if TEXT_COMMANDS.contains(&text) => self.text_argument(depth),
            "operatorname" => self.operator_name(depth),
            "textcolor" => self.raw_group().and_then(|_| self.argument(depth)),
            "mathit" | "mathsf" | "mathtt" | "mathnormal" | "mathrm" | "underbrace"
            | "overbrace" => self.argument(depth),
            "ce" => self.raw_group().map(chemistry_value),
            _ => {
                let font = Font::named(name)?;
                self.argument(depth).map(|mut value| {
                    value.text = map_font(font, &value.text);
                    value
                })
            }
        })
    }

    fn annotation(&mut self, name: &str, depth: usize) -> Option<Parsed<MathValue>> {
        Some(match name {
            "boxed" => self
                .argument(depth)
                .map(|value| MathValue::atom(format!("[{}]", value.text))),
            "pmod" => self
                .argument(depth)
                .map(|value| MathValue::traited(format!("(mod {})", value.text), Traits::OPERATOR)),
            "pod" => self
                .argument(depth)
                .map(|value| MathValue::atom(format!("({})", value.text))),
            "hspace" | "vspace" | "label" | "color" | "tag" => self.ignored_group(name),
            "phantom" | "hphantom" | "vphantom" => {
                self.argument(depth).map(|_| MathValue::default())
            }
            "overset" | "stackrel" => self.stacked(Script::Super, depth),
            "underset" => self.stacked(Script::Sub, depth),
            "substack" => self.substack(depth),
            "xrightarrow" => self.extensible_arrow("→", depth),
            "xleftarrow" => self.extensible_arrow("←", depth),
            _ => return None,
        })
    }

    fn decorated(&mut self, name: &str, depth: usize) -> Parsed<MathValue> {
        let mark = decoration(name).ok_or(Unsupported)?;
        self.decoration(name, mark, depth)
    }

    fn fraction(&mut self, stacking: Stacking, depth: usize) -> Parsed<MathValue> {
        let upper = self.argument(depth)?;
        let lower = self.argument(depth)?;
        combine(stacking, &upper, &lower)
    }

    fn operator_name(&mut self, depth: usize) -> Parsed<MathValue> {
        let limits = self.peek() == Some(b'*');
        if limits {
            self.pos += 1;
        }
        let mut value = self.text_argument(depth)?;
        if value.text.is_empty() {
            return Err(Unsupported);
        }
        value.traits = (value.traits | Traits::OPERATOR)
            .with(Traits::LIMIT, limits)
            .without(Traits::TEXT_MODE);
        value.atoms = 1;
        Ok(value)
    }

    fn paired_delimiter(&mut self, opening: bool) -> Parsed<MathValue> {
        self.left_depth = if opening {
            self.left_depth + 1
        } else {
            self.left_depth.checked_sub(1).ok_or(Unsupported)?
        };
        if self.left_depth > MAX_MATH_DEPTH {
            return Err(Unsupported);
        }
        self.delimiter()
    }

    fn delimiter(&mut self) -> Parsed<MathValue> {
        self.skip_spaces();
        let byte = self.peek().ok_or(Unsupported)?;
        self.pos += 1;
        match byte {
            b'\\' if self.peek().is_some_and(|next| next.is_ascii_alphabetic()) => {
                self.named_delimiter()
            }
            b'\\' => self.escaped_symbol(),
            b'.' => Ok(MathValue::default()),
            b'(' | b')' | b'[' | b']' | b'|' => Ok(MathValue::atom(char::from(byte).to_string())),
            _ => Err(Unsupported),
        }
    }

    fn named_delimiter(&mut self) -> Parsed<MathValue> {
        let glyph = symbol(self.command_name());
        self.skip_spaces();
        glyph
            .filter(|glyph| glyph.contains(|ch| DELIMITER_GLYPHS.contains(ch)))
            .map(MathValue::atom)
            .ok_or(Unsupported)
    }

    pub(super) fn escaped_symbol(&mut self) -> Parsed<MathValue> {
        let byte = self.peek().ok_or(Unsupported)?;
        self.pos += 1;
        match byte {
            b'|' => Ok(MathValue::atom("‖")),
            b'{' | b'}' | b'%' | b'$' | b'#' | b'_' | b'&' => {
                Ok(MathValue::atom(char::from(byte).to_string()))
            }
            b',' | b';' | b':' | b'>' | b'!' | b' ' => Ok(MathValue::blank(" ")),
            b'\\' if self.line_breaks => {
                self.skip_row_option();
                Ok(MathValue::blank("\n"))
            }
            _ => Err(Unsupported),
        }
    }

    fn skip_row_option(&mut self) {
        let rest = &self.input[self.pos..];
        if let Some((option, _)) = rest.split_once(']')
            && let Some(dimension) = option.strip_prefix('[')
            && is_row_dimension(dimension.trim())
        {
            self.pos += option.len() + 1;
        }
    }

    fn sqrt(&mut self, depth: usize) -> Parsed<MathValue> {
        self.skip_spaces();
        let degree = if self.peek() == Some(b'[') {
            self.pos += 1;
            Some(self.sequence(b']', depth + 1)?.text)
        } else {
            None
        };
        if degree.as_deref() == Some("") {
            return Err(Unsupported);
        }
        let radicand = self.argument(depth)?;
        let root = match degree.as_deref() {
            None | Some("2") => "√",
            Some("3") => "∛",
            Some("4") => "∜",
            Some(index) => return Ok(MathValue::atom(format!("root[{index}]({})", radicand.text))),
        };
        if simple_radicand(&radicand) {
            Ok(MathValue::traited(
                format!("{root}{}", radicand.text),
                Traits::RADICAL,
            ))
        } else {
            Ok(MathValue::atom(format!("{root}({})", radicand.text)))
        }
    }
}

fn simple_radicand(value: &MathValue) -> bool {
    if value.is(Traits::COMPOUND) || value.is(Traits::FRACTION) || value.text.is_empty() {
        return false;
    }
    value.text.chars().count() == 1
        || value
            .text
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.')
}
