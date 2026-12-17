use time::OffsetDateTime;

use super::chart::{MINI_WINDOW, mini, range_bar};
use super::font::{Fonts, Weight};
use super::scene::{
    BACKGROUND, BADGE, Bounds, GRID, MUTED_TEXT, Op, PRIMARY_TEXT, Point, Rgba, SECONDARY_TEXT,
    TextRun, return_color,
};
use super::text::Line;
use crate::stock::format::{
    format_amount, format_change, format_market_cap, format_price, format_return,
};
use crate::stock::indicators::{CandlePoint, RANGE_WINDOW};
use crate::stock::snapshot_model::SnapshotParts;

pub(super) const WIDTH: i32 = 880;
pub(super) const HEIGHT: i32 = 560;
const LEFT: i32 = 48;
const RIGHT: i32 = 832;
const MINIMUM_FIT_POINTS: u8 = 12;
const BADGE_PADDING: i32 = 12;
const BADGE_MINIMUM_WIDTH: i32 = 72;
const BADGE_HEIGHT: i32 = 30;
const BADGE_TOP: i32 = 35;
const RETURN_LABELS: [&str; 4] = ["1주", "1달", "3달", "1년"];
const RETURN_RIGHT: i32 = 290;
const RETURN_GAP: i32 = 8;
const LABEL_GAP: i32 = 16;

#[derive(Clone, Copy)]
struct Style {
    points: u8,
    weight: Weight,
    color: Rgba,
}

const fn regular(points: u8, color: Rgba) -> Style {
    Style {
        points,
        weight: Weight::Regular,
        color,
    }
}

#[derive(Clone, Copy)]
struct Span {
    x: i32,
    y: i32,
    right: i32,
}

struct Writer<'a> {
    fonts: &'a Fonts,
    ops: Vec<Op>,
}

impl Writer<'_> {
    fn measure(&self, value: &str, style: Style) -> Line<'_> {
        Line::new(
            self.fonts.face(style.weight),
            value,
            f64::from(style.points),
        )
    }

    fn draw(&mut self, text: String, at: Point, style: Style) {
        self.ops.push(Op::Text(TextRun {
            text,
            at,
            points: style.points,
            weight: style.weight,
            color: style.color,
        }));
    }

    fn text(&mut self, value: &str, (x, y): (i32, i32), style: Style) {
        self.draw(value.to_owned(), Point { x, y }, style);
    }

    fn text_right(&mut self, value: &str, (right, y): (i32, i32), style: Style) {
        let width = self.measure(value, style).width();
        self.text(value, (right - width, y), style);
    }

    fn ellipsized(&mut self, value: &str, span: Span, style: Style) -> String {
        let fitted = self.measure(value, style).fit(value, span.right - span.x);
        self.draw(
            fitted.clone(),
            Point {
                x: span.x,
                y: span.y,
            },
            style,
        );
        fitted
    }

    fn fitted(&self, value: &str, span: Span, mut style: Style) -> (String, Style) {
        let available = span.right - span.x;
        while style.points > MINIMUM_FIT_POINTS {
            if self.measure(value, style).fits(available) {
                return (value.to_owned(), style);
            }
            style.points -= 1;
        }
        (self.measure(value, style).fit(value, available), style)
    }

    fn fit_single(&mut self, value: &str, span: Span, style: Style) {
        let (text, style) = self.fitted(value, span, style);
        self.draw(
            text,
            Point {
                x: span.x,
                y: span.y,
            },
            style,
        );
    }

    fn fit_right(&mut self, value: &str, span: Span, style: Style) {
        let (text, style) = self.fitted(value, span, style);
        self.text_right(&text, (span.right, span.y), style);
    }

    fn badge_right(&mut self, label: &str) -> i32 {
        let style = regular(15, PRIMARY_TEXT);
        let line = self.measure(label, style);
        let text_width = line.width();
        let width = BADGE_MINIMUM_WIDTH.max(text_width + BADGE_PADDING * 2);
        let left = RIGHT - width;
        let text_height = chatbot_platform::numeric::saturating_i32(
            (f64::from(style.points) * 96.0 / 72.0).ceil(),
        );
        self.ops.push(Op::Rect(
            Bounds {
                left,
                top: BADGE_TOP,
                right: RIGHT,
                bottom: BADGE_TOP + BADGE_HEIGHT,
            },
            BADGE,
        ));
        let y = BADGE_TOP + i32::midpoint(BADGE_HEIGHT, text_height) - 2;
        self.text(label, (left + (width - text_width) / 2, y), style);
        left
    }
}

pub(super) fn layout(fonts: &Fonts, parts: &SnapshotParts) -> Vec<Op> {
    let mut writer = Writer {
        fonts,
        ops: vec![Op::Rect(
            Bounds {
                left: 0,
                top: 0,
                right: WIDTH,
                bottom: HEIGHT,
            },
            BACKGROUND,
        )],
    };
    header(&mut writer, parts);
    range(&mut writer, parts);
    returns(&mut writer, parts);
    footer(&mut writer, parts);
    writer.ops
}

fn header(writer: &mut Writer<'_>, parts: &SnapshotParts) {
    let badge_left = writer.badge_right(parts.market_state.label());
    let name_span = Span {
        x: LEFT,
        y: 62,
        right: badge_left - 20,
    };
    let name_style = Style {
        points: 26,
        weight: Weight::SemiBold,
        color: PRIMARY_TEXT,
    };
    writer.ellipsized(&parts.name, name_span, name_style);
    writer.text(&parts.symbol, (LEFT, 90), regular(15, MUTED_TEXT));
    let price = format_price(&parts.price_text, parts.currency);
    let price_span = Span {
        x: LEFT,
        y: 145,
        right: RIGHT,
    };
    writer.fit_single(&price, price_span, regular(42, PRIMARY_TEXT));
    let change_value = parts.change.map(|change| change.change);
    let change = format_change(
        parts.change.map(|change| (change.change, change.percent)),
        parts.currency,
    );
    let change_span = Span {
        x: LEFT,
        y: 181,
        right: 530,
    };
    writer.fit_single(
        &change,
        change_span,
        regular(21, return_color(change_value)),
    );
    let source = format!("토스증권 · {} 기준", month_day_time(parts.price_timestamp));
    writer.text_right(&source, (RIGHT, 181), regular(14, MUTED_TEXT));
}

fn range(writer: &mut Writer<'_>, parts: &SnapshotParts) {
    let bar = Bounds {
        left: LEFT,
        top: 214,
        right: RIGHT,
        bottom: 222,
    };
    writer.ops.extend(range_bar(
        bar,
        parts.period_low,
        parts.period_high,
        parts.price,
    ));
    let label = price_range_label(&parts.candles);
    let style = regular(16, MUTED_TEXT);
    let low = format!(
        "{label} 최저 {}",
        format_amount(parts.period_low, parts.currency)
    );
    let high = format!(
        "{label} 최고 {}",
        format_amount(parts.period_high, parts.currency)
    );
    let available = RIGHT - LEFT - LABEL_GAP;
    let high_width = writer.measure(&high, style).width();
    let low_width = writer.measure(&low, style).width();
    let low_limit = (available - high_width).max(low_width.min(available / 2));
    let low_span = Span {
        x: LEFT,
        y: 250,
        right: LEFT + low_limit,
    };
    let high_span = Span {
        x: RIGHT - (available - low_limit),
        y: 250,
        right: RIGHT,
    };
    writer.fit_single(&low, low_span, style);
    writer.fit_right(&high, high_span, style);
}

fn returns(writer: &mut Writer<'_>, parts: &SnapshotParts) {
    let mut y = 300;
    for (label, value) in RETURN_LABELS.into_iter().zip(parts.returns.values()) {
        let label_style = regular(17, SECONDARY_TEXT);
        writer.text(label, (LEFT, y), label_style);
        let span = Span {
            x: LEFT + writer.measure(label, label_style).width() + RETURN_GAP,
            y,
            right: RETURN_RIGHT,
        };
        writer.fit_right(
            &format_return(value),
            span,
            regular(18, return_color(value)),
        );
        y += 38;
    }
    let label = mini_chart_label(&parts.candles);
    writer.text(&label, (384, 293), regular(15, MUTED_TEXT));
    let window = &parts.candles[parts.candles.len().saturating_sub(MINI_WINDOW)..];
    writer.ops.extend(mini(window));
}

fn footer(writer: &mut Writer<'_>, parts: &SnapshotParts) {
    writer.ops.push(Op::Line {
        points: vec![Point { x: LEFT, y: 456 }, Point { x: RIGHT, y: 456 }],
        color: GRID,
        width: 1,
        dashed: false,
    });
    let style = regular(15, SECONDARY_TEXT);
    if let Some(latest) = parts.candles.last() {
        let daily = daily_line(latest, parts);
        let span = Span {
            x: LEFT,
            y: 490,
            right: RIGHT,
        };
        writer.fit_single(&daily, span, style);
    }
    let cap = format!(
        "시가총액 {}",
        format_market_cap(&parts.market_cap, parts.currency)
    );
    let span = Span {
        x: LEFT,
        y: 524,
        right: RIGHT,
    };
    writer.fit_single(&cap, span, regular(16, SECONDARY_TEXT));
}

fn daily_line(latest: &CandlePoint, parts: &SnapshotParts) -> String {
    let amount = |value| format_amount(value, parts.currency);
    format!(
        "{} 일봉 · 시가 {}   고가 {}   저가 {}",
        month_day(latest.time),
        amount(latest.open),
        amount(latest.high),
        amount(latest.low)
    )
}

pub(in crate::stock) const fn price_range_label(candles: &[CandlePoint]) -> &'static str {
    if candles.len() < RANGE_WINDOW {
        "조회기간"
    } else {
        "52주"
    }
}

pub(in crate::stock) fn mini_chart_label(candles: &[CandlePoint]) -> String {
    match (candles.first(), candles.last()) {
        (Some(first), Some(last)) if candles.len() < MINI_WINDOW => format!(
            "{}–{} · {}거래일",
            month_day(first.time),
            month_day(last.time),
            candles.len()
        ),
        _ => "최근 3개월 · 시작가 대비".to_owned(),
    }
}

fn month_day(time: OffsetDateTime) -> String {
    format!("{:02}/{:02}", u8::from(time.month()), time.day())
}

pub(super) fn month_day_time(time: OffsetDateTime) -> String {
    format!(
        "{} {:02}:{:02}",
        month_day(time),
        time.hour(),
        time.minute()
    )
}
