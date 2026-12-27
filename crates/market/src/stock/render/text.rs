use super::font::{Face, Glyph, Scale};

pub(super) const MAX_TEXT_CHARS: usize = 256;
const ELLIPSIS: &str = "…";

pub(super) struct Line<'a> {
    face: &'a Face,
    scale: Scale,
    chars: Vec<char>,
    glyphs: Vec<Glyph>,
    starts: Vec<i32>,
    truncated: bool,
}

impl<'a> Line<'a> {
    pub(super) fn new(face: &'a Face, text: &str, points: f64) -> Self {
        let scale = face.scale(points);
        let (glyphs, truncated) = face.glyphs(text, MAX_TEXT_CHARS);
        let chars: Vec<char> = text.chars().take(glyphs.len()).collect();
        let mut starts = Vec::with_capacity(glyphs.len() + 1);
        let mut cursor = 0_i32;
        starts.push(cursor);
        for glyph in &glyphs {
            cursor = cursor.saturating_add(scale.units(glyph.advance));
            starts.push(cursor);
        }
        Self {
            face,
            scale,
            chars,
            glyphs,
            starts,
            truncated,
        }
    }

    pub(super) const fn scale(&self) -> Scale {
        self.scale
    }

    pub(super) fn glyphs(&self) -> &[Glyph] {
        &self.glyphs
    }

    fn ink(&self, index: usize) -> Option<i32> {
        let glyph = self.glyphs.get(index)?;
        let ink = self.scale.units(glyph.ink_right?);
        Some(self.starts[index].saturating_add(ink))
    }

    pub(super) fn width(&self) -> i32 {
        let ink = (0..self.glyphs.len())
            .filter_map(|index| self.ink(index))
            .max();
        let end = self.starts.last().copied().unwrap_or(0);
        ceil_pixels(ink.unwrap_or(0).max(end))
    }

    pub(super) fn fits(&self, available: i32) -> bool {
        !self.truncated && self.width() <= available
    }

    pub(super) fn fit(&self, text: &str, available: i32) -> String {
        if self.fits(available) {
            return text.to_owned();
        }
        let (suffix, _) = self.face.glyphs(ELLIPSIS, 1);
        let suffix_right = suffix.first().map_or(0, |glyph| {
            let ink = glyph.ink_right.map_or(0, |ink| self.scale.units(ink));
            ink.max(self.scale.units(glyph.advance))
        });
        let lead = self
            .chars
            .iter()
            .take_while(|character| character.is_whitespace())
            .count();
        let last = if self.truncated {
            self.chars.len()
        } else {
            self.chars.len().saturating_sub(1)
        };
        let prefixes = Prefixes::new(self, lead);
        (lead + 1..=last)
            .rev()
            .map(|end| prefixes.trimmed_end(end))
            .find(|&end| end > lead && prefixes.width(end, suffix_right) <= available)
            .map_or_else(
                || ELLIPSIS.to_owned(),
                |end| {
                    let mut fitted: String = self.chars[lead..end].iter().collect();
                    fitted.push_str(ELLIPSIS);
                    fitted
                },
            )
    }
}

struct Prefixes<'a> {
    line: &'a Line<'a>,
    base: i32,
    ink_before: Vec<i32>,
    trimmed: Vec<usize>,
}

impl<'a> Prefixes<'a> {
    fn new(line: &'a Line<'a>, lead: usize) -> Self {
        let base = line.starts.get(lead).copied().unwrap_or(0);
        let mut ink_before = vec![i32::MIN; line.chars.len() + 1];
        let mut trimmed = vec![0; line.chars.len() + 1];
        for index in 0..line.chars.len() {
            let ink = if index >= lead {
                line.ink(index).map_or(i32::MIN, |ink| ink - base)
            } else {
                i32::MIN
            };
            ink_before[index + 1] = ink_before[index].max(ink);
            trimmed[index + 1] = if line.chars[index].is_whitespace() {
                trimmed[index]
            } else {
                index + 1
            };
        }
        Self {
            line,
            base,
            ink_before,
            trimmed,
        }
    }

    fn trimmed_end(&self, end: usize) -> usize {
        self.trimmed[end]
    }

    fn width(&self, end: usize, suffix_right: i32) -> i32 {
        let cursor = self.line.starts[end] - self.base;
        ceil_pixels(
            self.ink_before[end]
                .max(cursor.saturating_add(suffix_right))
                .max(0),
        )
    }
}

const fn ceil_pixels(fixed: i32) -> i32 {
    let fixed = if fixed < 0 { 0 } else { fixed };
    fixed.saturating_add(63) >> 6
}
