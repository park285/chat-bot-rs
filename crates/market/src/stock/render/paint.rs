use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, StrokeDash, Transform,
};

use super::super::error::RenderError;
use super::card::{HEIGHT, WIDTH};
use super::font::{Clip, Fonts};
use super::scene::{Bounds, Op, Point, Rgba, TextRun};
use super::text::Line;

const DASH: [f32; 2] = [4.0, 4.0];

fn paint(color: Rgba, anti_alias: bool) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.red, color.green, color.blue, color.alpha);
    paint.anti_alias = anti_alias;
    paint
}

fn coordinate(value: i32) -> f32 {
    f32::from(i16::try_from(value).unwrap_or(if value < 0 { i16::MIN } else { i16::MAX }))
}

fn polyline(points: &[Point], close: bool) -> Option<tiny_skia::Path> {
    let (first, rest) = points.split_first()?;
    let mut builder = PathBuilder::new();
    builder.move_to(coordinate(first.x), coordinate(first.y));
    for point in rest {
        builder.line_to(coordinate(point.x), coordinate(point.y));
    }
    if close {
        builder.close();
    }
    builder.finish()
}

pub(super) fn encode(fonts: &Fonts, ops: &[Op]) -> Result<Vec<u8>, RenderError> {
    let width = u32::try_from(WIDTH).map_err(|_| RenderError::Canvas)?;
    let height = u32::try_from(HEIGHT).map_err(|_| RenderError::Canvas)?;
    let mut pixmap = Pixmap::new(width, height).ok_or(RenderError::Canvas)?;
    for op in ops {
        draw(&mut pixmap, fonts, op)?;
    }
    pixmap
        .encode_png()
        .map_err(|error| RenderError::Encode(Box::new(error)))
}

fn draw(pixmap: &mut Pixmap, fonts: &Fonts, op: &Op) -> Result<(), RenderError> {
    match op {
        Op::Rect(bounds, color) => rect(pixmap, *bounds, *color),
        Op::Text(run) => text(pixmap, fonts, run)?,
        Op::Line {
            points,
            color,
            width,
            dashed,
        } => line(pixmap, points, *color, *width, *dashed),
        Op::Area(points, color) => {
            if let Some(path) = polyline(points, true) {
                pixmap.fill_path(
                    &path,
                    &paint(*color, true),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
    Ok(())
}

fn rect(pixmap: &mut Pixmap, bounds: Bounds, color: Rgba) {
    if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return;
    }
    if let Some(rect) = Rect::from_ltrb(
        coordinate(bounds.left),
        coordinate(bounds.top),
        coordinate(bounds.right),
        coordinate(bounds.bottom),
    ) {
        pixmap.fill_rect(rect, &paint(color, false), Transform::identity(), None);
    }
}

fn line(pixmap: &mut Pixmap, points: &[Point], color: Rgba, width: u8, dashed: bool) {
    let Some(path) = polyline(points, false) else {
        return;
    };
    let stroke = Stroke {
        width: f32::from(width),
        line_cap: LineCap::Butt,
        line_join: LineJoin::Round,
        dash: dashed
            .then(|| StrokeDash::new(DASH.to_vec(), 0.0))
            .flatten(),
        ..Stroke::default()
    };
    pixmap.stroke_path(
        &path,
        &paint(color, true),
        &stroke,
        Transform::identity(),
        None,
    );
}

fn text(pixmap: &mut Pixmap, fonts: &Fonts, run: &TextRun) -> Result<(), RenderError> {
    let face = fonts.face(run.weight);
    let line = Line::new(face, &run.text, f64::from(run.points));
    let origin = (coordinate(run.at.x), coordinate(run.at.y));
    let clip = Clip {
        origin,
        right: coordinate(WIDTH),
    };
    if let Some(path) = face.outline(line.glyphs(), line.scale(), clip)? {
        pixmap.fill_path(
            &path,
            &paint(run.color, true),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    Ok(())
}
