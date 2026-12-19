use super::font::Weight;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl Rgba {
    const fn opaque(red: u8, green: u8, blue: u8) -> Self {
        Self {
            red,
            green,
            blue,
            alpha: u8::MAX,
        }
    }

    pub(super) const fn with_alpha(self, alpha: u8) -> Self {
        Self { alpha, ..self }
    }
}

pub(super) const BACKGROUND: Rgba = Rgba::opaque(0xff, 0xff, 0xff);
pub(super) const PRIMARY_TEXT: Rgba = Rgba::opaque(0x19, 0x1f, 0x28);
pub(super) const SECONDARY_TEXT: Rgba = Rgba::opaque(0x4e, 0x59, 0x68);
pub(super) const MUTED_TEXT: Rgba = Rgba::opaque(0x6b, 0x76, 0x84);
pub(super) const GRID: Rgba = Rgba::opaque(0xe5, 0xe8, 0xeb);
pub(super) const POSITIVE: Rgba = Rgba::opaque(0xd9, 0x2d, 0x4c);
pub(super) const NEGATIVE: Rgba = Rgba::opaque(0x24, 0x66, 0xcf);
pub(super) const BADGE: Rgba = Rgba::opaque(0xf2, 0xf4, 0xf6);
pub(super) const RANGE_TRACK: Rgba = Rgba::opaque(0xe5, 0xe8, 0xeb);

pub(super) fn change_color(value: f64) -> Rgba {
    if value < 0.0 { NEGATIVE } else { POSITIVE }
}

pub(super) fn return_color(value: Option<f64>) -> Rgba {
    value.map_or(MUTED_TEXT, change_color)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub text: String,
    pub at: Point,
    pub points: u8,
    pub weight: Weight,
    pub color: Rgba,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Rect(Bounds, Rgba),
    Text(TextRun),
    Line {
        points: Vec<Point>,
        color: Rgba,
        width: u8,
        dashed: bool,
    },
    Area(Vec<Point>, Rgba),
}
