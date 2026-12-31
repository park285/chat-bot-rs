mod render;

use super::font::Weight;
use super::*;
use crate::stock::indicators::CandlePoint;

impl Renderer {
    pub(in super::super) fn measure(&self, text: &str, weight: Weight, points: f64) -> i32 {
        text::Line::new(self.fonts.face(weight), text, points).width()
    }

    pub(in super::super) fn missing_glyphs(&self, weight: Weight, text: &str) -> Vec<char> {
        let face = self.fonts.face(weight);
        text.chars()
            .filter(|character| !character.is_whitespace() && !face.covers(*character))
            .collect()
    }

    pub(in super::super) fn ellipsize(
        &self,
        text: &str,
        weight: Weight,
        points: f64,
        available: i32,
    ) -> String {
        text::Line::new(self.fonts.face(weight), text, points).fit(text, available)
    }

    pub(in super::super) const fn price_range_label(candles: &[CandlePoint]) -> &'static str {
        card::price_range_label(candles)
    }

    pub(in super::super) fn mini_chart_label(candles: &[CandlePoint]) -> String {
        card::mini_chart_label(candles)
    }
}
