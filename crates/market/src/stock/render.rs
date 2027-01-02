mod card;
mod chart;
mod font;
mod paint;
mod scene;
mod text;

use super::error::RenderError;
use std::fmt;

pub(super) use scene::Op;

use super::snapshot_model::Snapshot;
use font::Fonts;

#[derive(Clone)]
pub struct Renderer {
    fonts: Fonts,
}

impl fmt::Debug for Renderer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Renderer").finish_non_exhaustive()
    }
}

impl Renderer {
    pub fn new() -> Result<Self, RenderError> {
        Ok(Self {
            fonts: Fonts::load()?,
        })
    }

    pub(super) fn layout(&self, snapshot: &Snapshot) -> Vec<Op> {
        card::layout(&self.fonts, snapshot.parts())
    }

    pub fn render(&self, snapshot: &Snapshot) -> Result<Vec<u8>, RenderError> {
        paint::encode(&self.fonts, &self.layout(snapshot))
    }
}

#[cfg(test)]
mod tests;
