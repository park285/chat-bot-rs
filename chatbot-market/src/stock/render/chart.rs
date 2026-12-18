use super::scene::{Bounds, GRID, MUTED_TEXT, Op, POSITIVE, Point, RANGE_TRACK, change_color};
use crate::stock::indicators::CandlePoint;

pub(super) const MINI_WINDOW: usize = 63;
const MINI: Bounds = Bounds {
    left: 384,
    top: 312,
    right: 832,
    bottom: 428,
};
const MINI_PLOT_INSET: i32 = 10;
const AREA_ALPHA: u8 = 20;
const LINE_WIDTH: u8 = 3;
const DOT_RADIUS: i32 = 3;

pub(super) fn range_bar(bar: Bounds, low: f64, high: f64, price: f64) -> [Op; 2] {
    let spread = high - low;
    let ratio = if spread > 0.0 {
        ((price - low) / spread).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = chatbot_platform::numeric::saturating_i32(
        (f64::from(bar.right - bar.left) * ratio).round(),
    );
    [
        Op::Rect(bar, RANGE_TRACK),
        Op::Rect(
            Bounds {
                right: bar.left + filled,
                ..bar
            },
            POSITIVE,
        ),
    ]
}

fn close_range(candles: &[CandlePoint]) -> (f64, f64) {
    let (minimum, maximum) = candles.iter().fold(
        (f64::INFINITY, f64::NEG_INFINITY),
        |(minimum, maximum), candle| (minimum.min(candle.close), maximum.max(candle.close)),
    );
    let spread = maximum - minimum;
    if spread == 0.0 {
        let padding = (minimum.abs() * 0.05).max(1.0);
        return (minimum - padding, maximum + padding);
    }
    let padding = spread * 0.05;
    (minimum - padding, maximum + padding)
}

fn map_y(value: f64, (minimum, maximum): (f64, f64), height: i32) -> i32 {
    if maximum <= minimum {
        return height / 2;
    }
    let ratio = ((value - minimum) / (maximum - minimum)).clamp(0.0, 1.0);
    height - chatbot_platform::numeric::saturating_i32((ratio * f64::from(height)).round())
}

fn count_as_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

pub(in crate::stock) fn plot(candles: &[CandlePoint]) -> Vec<Point> {
    let range = close_range(candles);
    let width = MINI.right - MINI.left;
    let height = MINI.bottom - MINI.top - MINI_PLOT_INSET;
    let last = count_as_f64(candles.len().saturating_sub(1).max(1));
    candles
        .iter()
        .enumerate()
        .map(|(index, candle)| Point {
            x: chatbot_platform::numeric::saturating_i32(
                (count_as_f64(index) / last * f64::from(width)).round(),
            ),
            y: map_y(candle.close, range, height),
        })
        .collect()
}

const fn offset(point: Point) -> Point {
    Point {
        x: point.x + MINI.left,
        y: point.y + MINI.top,
    }
}

pub(super) fn mini(candles: &[CandlePoint]) -> Vec<Op> {
    let points = plot(candles);
    match points.as_slice() {
        [] => Vec::new(),
        [only] => vec![dot(only.y)],
        _ => segments(candles, &points),
    }
}

const fn dot(y: i32) -> Op {
    let center = offset(Point {
        x: (MINI.right - MINI.left) / 2,
        y,
    });
    Op::Rect(
        Bounds {
            left: center.x - DOT_RADIUS,
            top: center.y - DOT_RADIUS,
            right: center.x + DOT_RADIUS,
            bottom: center.y + DOT_RADIUS,
        },
        MUTED_TEXT,
    )
}

struct Segments {
    ops: Vec<Op>,
    baseline: i32,
    current: Vec<Point>,
}

impl Segments {
    fn flush(&mut self, change: f64, restart: Point) {
        let points = std::mem::replace(&mut self.current, vec![restart]);
        if points.len() < 2 {
            return;
        }
        let color = if change == 0.0 {
            MUTED_TEXT
        } else {
            change_color(change)
        };
        let mut area = points.clone();
        area.push(Point {
            x: points[points.len() - 1].x,
            y: self.baseline,
        });
        area.push(Point {
            x: points[0].x,
            y: self.baseline,
        });
        area.push(points[0]);
        self.ops.push(Op::Area(area, color.with_alpha(AREA_ALPHA)));
        self.ops.push(Op::Line {
            points,
            color,
            width: LINE_WIDTH,
            dashed: false,
        });
    }
}

fn segments(candles: &[CandlePoint], points: &[Point]) -> Vec<Op> {
    let points: Vec<Point> = points.iter().copied().map(offset).collect();
    let baseline = points[0].y;
    let dashed = Op::Line {
        points: vec![
            Point {
                x: MINI.left,
                y: baseline,
            },
            Point {
                x: MINI.right,
                y: baseline,
            },
        ],
        color: GRID,
        width: 1,
        dashed: true,
    };
    let mut segments = Segments {
        ops: vec![dashed],
        baseline,
        current: vec![points[0]],
    };
    let first_close = candles[0].close;
    for (index, pair) in points.windows(2).enumerate() {
        let previous = candles[index].close - first_close;
        let current = candles[index + 1].close - first_close;
        if previous < 0.0 && current > 0.0 || previous > 0.0 && current < 0.0 {
            let ratio = -previous / (current - previous);
            let crossing = Point {
                x: pair[0].x
                    + chatbot_platform::numeric::saturating_i32(
                        (ratio * f64::from(pair[1].x - pair[0].x)).round(),
                    ),
                y: baseline,
            };
            segments.current.push(crossing);
            segments.flush(previous, crossing);
        }
        segments.current.push(pair[1]);
        if current == 0.0 {
            segments.flush(previous, pair[1]);
        }
    }
    let last_change = candles[candles.len() - 1].close - first_close;
    segments.flush(last_change, points[points.len() - 1]);
    segments.ops
}
