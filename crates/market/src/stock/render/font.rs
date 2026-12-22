#[cfg(test)]
mod tests;

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::PathBuilder;

use super::RenderError;

const REGULAR: &[u8] = include_bytes!("../assets/fonts/Pretendard-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Pretendard-SemiBold.ttf");
const PIXELS_PER_POINT: f64 = 96.0 / 72.0;
const MAX_FIXED_SCALE: f64 = 64.0 * 1024.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    SemiBold,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Glyph {
    pub(super) id: GlyphId,
    pub(super) advance: i32,
    pub(super) ink_right: Option<i32>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Clip {
    pub(super) origin: (f32, f32),
    pub(super) right: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Scale {
    fixed: i32,
    units_per_em: i32,
}

impl Scale {
    pub(super) const fn units(self, value: i32) -> i32 {
        let product = self.fixed.saturating_mul(value);
        let half = self.units_per_em / 2;
        let rounded = if product >= 0 {
            product.saturating_add(half)
        } else {
            product.saturating_sub(half)
        };
        rounded / self.units_per_em
    }

    fn pixels_per_em(self) -> f32 {
        fixed_to_pixels(self.fixed)
    }
}

#[derive(Clone)]
pub(super) struct Face {
    font: FontRef<'static>,
    units_per_em: i32,
}

impl Face {
    fn load(data: &'static [u8]) -> Result<Self, RenderError> {
        let font = FontRef::new(data).map_err(|_| RenderError::Font)?;
        let units_per_em = i32::from(
            font.metrics(Size::unscaled(), LocationRef::default())
                .units_per_em,
        );
        if units_per_em <= 0 {
            return Err(RenderError::Font);
        }
        Ok(Self { font, units_per_em })
    }

    pub(super) fn scale(&self, points: f64) -> Scale {
        let fixed = (points * PIXELS_PER_POINT * 64.0).round();
        Scale {
            fixed: chatbot_platform::numeric::saturating_i32(fixed.clamp(0.0, MAX_FIXED_SCALE)),
            units_per_em: self.units_per_em,
        }
    }

    #[cfg(test)]
    pub(super) fn covers(&self, character: char) -> bool {
        self.font.charmap().map(character).is_some()
    }

    pub(super) fn glyphs(&self, text: &str, limit: usize) -> (Vec<Glyph>, bool) {
        let charmap = self.font.charmap();
        let space = charmap.map(' ');
        let metrics = self
            .font
            .glyph_metrics(Size::unscaled(), LocationRef::default());
        let mut characters = text.chars();
        let glyphs = characters
            .by_ref()
            .take(limit)
            .map(|character| {
                let id = charmap
                    .map(character)
                    .or_else(|| space.filter(|_| character.is_whitespace()))
                    .unwrap_or(GlyphId::NOTDEF);
                Glyph {
                    id,
                    advance: metrics.advance_width(id).map_or(0, font_units),
                    ink_right: metrics.bounds(id).map(|bounds| font_units(bounds.x_max)),
                }
            })
            .collect();
        (glyphs, characters.next().is_some())
    }

    pub(super) fn outline(
        &self,
        glyphs: &[Glyph],
        scale: Scale,
        clip: Clip,
    ) -> Result<Option<tiny_skia::Path>, RenderError> {
        let Clip {
            origin,
            right: limit,
        } = clip;
        let outlines = self.font.outline_glyphs();
        let size = Size::new(scale.pixels_per_em());
        let mut pen = Pen {
            builder: PathBuilder::new(),
            origin,
        };
        let mut cursor = 0_i32;
        for glyph in glyphs {
            pen.origin.0 = origin.0 + fixed_to_pixels(cursor);
            if pen.origin.0 > limit {
                break;
            }
            if let Some(outline) = outlines.get(glyph.id) {
                outline
                    .draw(
                        DrawSettings::unhinted(size, LocationRef::default()),
                        &mut pen,
                    )
                    .map_err(|_| RenderError::Font)?;
            }
            cursor = cursor.saturating_add(scale.units(glyph.advance));
        }
        Ok(pen.builder.finish())
    }
}

fn font_units(units: f32) -> i32 {
    chatbot_platform::numeric::saturating_i32(f64::from(units.round()))
}

fn fixed_to_pixels(value: i32) -> f32 {
    let [high0, high1, low0, low1] = value.to_be_bytes();
    let high = f32::from(i16::from_be_bytes([high0, high1]));
    let low = f32::from(u16::from_be_bytes([low0, low1]));
    let scaled = high * 65_536.0;
    (scaled + low) / 64.0
}

#[derive(Clone)]
pub(super) struct Fonts {
    regular: Face,
    semibold: Face,
}

impl Fonts {
    pub(super) fn load() -> Result<Self, RenderError> {
        Ok(Self {
            regular: Face::load(REGULAR)?,
            semibold: Face::load(SEMIBOLD)?,
        })
    }

    pub(super) const fn face(&self, weight: Weight) -> &Face {
        match weight {
            Weight::Regular => &self.regular,
            Weight::SemiBold => &self.semibold,
        }
    }
}

struct Pen {
    builder: PathBuilder,
    origin: (f32, f32),
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(self.origin.0 + x, self.origin.1 - y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(self.origin.0 + x, self.origin.1 - y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (left, baseline) = self.origin;
        self.builder
            .quad_to(left + cx0, baseline - cy0, left + x, baseline - y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (left, baseline) = self.origin;
        self.builder.cubic_to(
            left + cx0,
            baseline - cy0,
            left + cx1,
            baseline - cy1,
            left + x,
            baseline - y,
        );
    }

    fn close(&mut self) {
        self.builder.close();
    }
}
