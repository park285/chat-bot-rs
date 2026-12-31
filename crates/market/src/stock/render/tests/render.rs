use std::thread;

use time::{Duration, OffsetDateTime, UtcOffset};
use tiny_skia::Pixmap;

use crate::market::{Currency, Market};
use crate::stock::aliases::RULEPACK;
use crate::stock::indicators::CandlePoint;
use crate::stock::render::Op;
use crate::stock::render::chart::plot;
use crate::stock::render::font::Weight;
use crate::stock::render::scene::{Rgba, TextRun};
use crate::stock::{
    InvalidSnapshot, MarketState, PeriodReturns, PriceChange, Renderer, Snapshot, SnapshotParts,
};

const BADGE: Rgba = Rgba {
    red: 0xf2,
    green: 0xf4,
    blue: 0xf6,
    alpha: 0xff,
};
const POSITIVE: Rgba = Rgba {
    red: 0xd9,
    green: 0x2d,
    blue: 0x4c,
    alpha: 0xff,
};
const NEGATIVE: Rgba = Rgba {
    red: 0x24,
    green: 0x66,
    blue: 0xcf,
    alpha: 0xff,
};
const CARD_LABELS: &str = "1주 1달 3달 1년 토스증권 · 기준 최저 최고 시가총액 일봉 시가 고가 저가 조회기간 52주 – 거래일 최근 3개월 시작가 대비 전일 데이터 부족 원 조 억 $ % ( ) + - . , : / …";
const REQUIRED_GLYPHS: &str = "삼성전자 아이렌 요약 지표 장 종료 가격 거래량 원 달러 주 최고 최저 년 일봉 시가총액 데이터 부족 … ₩$%+-.,:()0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

type Mutation = (fn(&mut SnapshotParts), InvalidSnapshot);
type ColorCase = (&'static [f64], bool, bool);

struct MiniLines {
    colors: Vec<Rgba>,
    baseline: i32,
    points: Vec<(Rgba, i32)>,
}

fn renderer() -> Renderer {
    Renderer::new().expect("embedded fonts load")
}

pub(super) fn candles(closes: &[f64]) -> Vec<CandlePoint> {
    let kst = UtcOffset::from_hms(9, 0, 0).expect("KST offset is valid");
    let start = OffsetDateTime::from_unix_timestamp(1_780_000_000).expect("fixture time is valid");
    closes
        .iter()
        .zip(0_i64..)
        .map(|(&close, day)| CandlePoint {
            time: (start + Duration::days(day)).to_offset(kst),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        })
        .collect()
}

fn parts(closes: &[f64]) -> SnapshotParts {
    let candles = candles(closes);
    let last = candles.last().expect("fixture has candles");
    SnapshotParts {
        symbol: "005930".to_owned(),
        name: "삼성전자".to_owned(),
        market: Market::Kospi,
        currency: Currency::Krw,
        price_text: "71000".to_owned(),
        price: 71_000.0,
        price_timestamp: last.time,
        change: Some(PriceChange {
            previous_close: 70_000.0,
            change: 1_000.0,
            percent: 1.428_571_428_571_428_6,
        }),
        period_high: closes.iter().copied().fold(f64::MIN, f64::max),
        period_low: closes.iter().copied().fold(f64::MAX, f64::min),
        returns: PeriodReturns {
            week: Some(1.5),
            month: Some(-2.25),
            quarter: None,
            year: None,
        },
        market_cap: "423850000000000".to_owned(),
        market_state: MarketState::Regular,
        candles,
    }
}

fn snapshot(parts: SnapshotParts) -> Snapshot {
    Snapshot::new(parts).expect("fixture snapshot is valid")
}

fn text_runs(ops: &[Op]) -> impl Iterator<Item = &TextRun> {
    ops.iter().filter_map(|op| match op {
        Op::Text(run) => Some(run),
        _ => None,
    })
}

fn badge_left(ops: &[Op]) -> i32 {
    ops.iter()
        .find_map(|op| match op {
            Op::Rect(bounds, color) if *color == BADGE => Some(bounds.left),
            _ => None,
        })
        .expect("card draws a market state badge")
}

#[test]
fn card_is_one_white_880_by_560_png() {
    let png = renderer()
        .render(&snapshot(parts(&[70_000.0, 71_500.0, 69_000.0, 71_000.0])))
        .expect("card renders");
    let image = Pixmap::decode_png(&png).expect("card is a PNG");
    assert_eq!((image.width(), image.height()), (880, 560));
    let white = image.pixel(0, 0).expect("corner pixel exists");
    assert_eq!(
        (white.red(), white.green(), white.blue(), white.alpha()),
        (255, 255, 255, 255)
    );
    let inked = image
        .pixels()
        .iter()
        .filter(|pixel| pixel.red() < 200)
        .count();
    assert!(inked > 2_000, "{inked}");
}

#[test]
fn concurrent_renders_produce_identical_cards() {
    let renderer = renderer();
    let card = snapshot(parts(&[100.0, 120.0, 80.0, 110.0]));
    let expected = renderer.render(&card).expect("card renders");
    thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| renderer.render(&card).expect("card renders")))
            .collect();
        for worker in workers {
            assert_eq!(worker.join().expect("render thread completes"), expected);
        }
    });
}

#[test]
fn long_names_are_ellipsized_before_the_badge() {
    let renderer = renderer();
    let mut long = parts(&[100.0, 101.0]);
    long.name = "Taiwan Semiconductor Manufacturing Company Limited Sponsored ADR".to_owned();
    let ops = renderer.layout(&snapshot(long));
    let title = text_runs(&ops)
        .find(|run| run.weight == Weight::SemiBold && run.points == 26)
        .expect("title is drawn");
    assert!(title.text.ends_with('…'), "{}", title.text);
    let width = renderer.measure(&title.text, Weight::SemiBold, 26.0);
    assert!(
        title.at.x + width <= badge_left(&ops),
        "{} + {width}",
        title.at.x
    );
}

#[test]
fn badges_fit_every_market_state() {
    let renderer = renderer();
    for state in MarketState::ALL {
        let mut card = parts(&[100.0, 101.0]);
        card.market_state = state;
        let card = snapshot(card);
        let ops = renderer.layout(&card);
        let width = 832 - badge_left(&ops);
        let label = renderer.measure(state.label(), Weight::Regular, 15.0);
        assert!(
            width >= (label + 24).max(72),
            "{state:?}: {width} < {label}"
        );
        assert!(
            text_runs(&ops).any(|run| run.text == state.label()),
            "{state:?}"
        );
        renderer.render(&card).expect("card renders");
    }
}

#[test]
fn minimum_size_text_is_ellipsized_within_the_span() {
    let renderer = renderer();
    let fitted = renderer.ellipsize(
        &"아주긴가격변동문자열".repeat(20),
        Weight::Regular,
        12.0,
        160,
    );
    assert!(fitted.ends_with('…'), "{fitted}");
    assert!(renderer.measure(&fitted, Weight::Regular, 12.0) <= 160);
    assert_eq!(renderer.ellipsize("가나다", Weight::Regular, 12.0, 0), "…");
}

#[test]
fn malformed_snapshots_are_rejected_before_rendering() {
    let cases: [Mutation; 8] = [
        (|card| card.price = f64::NAN, InvalidSnapshot::Price),
        (
            |card| card.candles[0].volume = -1.0,
            InvalidSnapshot::CandleValues,
        ),
        (
            |card| card.candles[0].high = card.candles[0].close - 1.0,
            InvalidSnapshot::CandleValues,
        ),
        (
            |card| card.candles[1].close = f64::NAN,
            InvalidSnapshot::NonFiniteCandle,
        ),
        (
            |card| card.returns.week = Some(f64::INFINITY),
            InvalidSnapshot::Return,
        ),
        (|card| card.candles.clear(), InvalidSnapshot::EmptyHistory),
        (|card| card.candles.swap(0, 1), InvalidSnapshot::CandleOrder),
        (|card| card.symbol.clear(), InvalidSnapshot::Identity),
    ];
    for (mutate, expected) in cases {
        let mut card = parts(&[100.0, 101.0, 102.0]);
        mutate(&mut card);
        assert_eq!(Snapshot::new(card).err(), Some(expected));
    }
    let long = parts(&vec![100.0; 254]);
    assert_eq!(
        Snapshot::new(long).err(),
        Some(InvalidSnapshot::LongHistory)
    );
    let mut cap = parts(&[100.0]);
    cap.market_cap = "12a".to_owned();
    assert_eq!(Snapshot::new(cap).err(), Some(InvalidSnapshot::MarketCap));
}

#[test]
fn mini_chart_points_stay_inside_the_plot_for_extreme_series() {
    let series: [&[f64]; 6] = [
        &[f64::MAX, f64::MIN_POSITIVE, f64::MAX],
        &[f64::MIN_POSITIVE; 3],
        &[1.0],
        &[1.0e-300, 1.0e300],
        &[5.0, 5.0, 5.0, 5.0],
        &[1.0, 1.0e308, 1.0, 1.0e308, 1.0],
    ];
    for closes in series {
        for point in plot(&candles(closes)) {
            assert!(
                (0..=448).contains(&point.x) && (0..=116).contains(&point.y),
                "{closes:?}: {point:?}"
            );
        }
    }
}

fn mini_lines(closes: &[f64]) -> MiniLines {
    let ops = renderer().layout(&snapshot(parts(closes)));
    let mut colors = Vec::new();
    let mut baseline = None;
    let mut points = Vec::new();
    for op in ops {
        let Op::Line {
            points: line,
            color,
            width,
            dashed,
        } = op
        else {
            continue;
        };
        if dashed {
            baseline = line.first().map(|point| point.y);
        } else if width == 3 {
            colors.push(color);
            points.extend(line.iter().map(|point| (color, point.y)));
        }
    }
    MiniLines {
        colors,
        baseline: baseline.expect("mini chart draws a baseline"),
        points,
    }
}

#[test]
fn mini_chart_colors_gains_above_and_losses_below_the_baseline() {
    let table: [ColorCase; 5] = [
        (&[100.0, 120.0, 80.0, 110.0, 90.0], true, true),
        (&[100.0, 120.0, 100.0, 80.0, 100.0], true, true),
        (&[100.0, 110.0, 120.0], true, false),
        (&[100.0, 90.0, 80.0], false, true),
        (&[100.0, 100.0, 100.0], false, false),
    ];
    for (closes, positive, negative) in table {
        let MiniLines {
            colors,
            baseline,
            points,
        } = mini_lines(closes);
        assert_eq!(colors.contains(&POSITIVE), positive, "{closes:?}");
        assert_eq!(colors.contains(&NEGATIVE), negative, "{closes:?}");
        for (color, y) in points {
            assert!(color != POSITIVE || y <= baseline, "{closes:?}");
            assert!(color != NEGATIVE || y >= baseline, "{closes:?}");
        }
    }
}

#[test]
fn worst_case_card_inputs_render_with_bounded_text_work() {
    let renderer = renderer();
    let capped = renderer.measure(&"가".repeat(256), Weight::SemiBold, 26.0);
    assert_eq!(
        renderer.measure(&"가".repeat(1_000_000), Weight::SemiBold, 26.0),
        capped
    );
    let closes: Vec<f64> = (0..253)
        .map(|day| {
            if day % 2 == 0 {
                f64::MIN_POSITIVE
            } else {
                f64::MAX / 2.0
            }
        })
        .collect();
    let mut worst = parts(&closes);
    worst.name = "가나다라마바사 ".repeat(125_000);
    worst.price_text = "9".repeat(64);
    worst.price = 1.0e63;
    worst.market_cap = "9".repeat(128);
    let ops = renderer.layout(&snapshot(worst.clone()));
    let drawn = text_runs(&ops)
        .find(|run| run.weight == Weight::SemiBold && run.points == 26)
        .expect("title is drawn");
    assert!(
        drawn.text.ends_with('…') && drawn.text.chars().count() < 64,
        "{}",
        drawn.text
    );
    let png = renderer
        .render(&snapshot(worst))
        .expect("worst-case card renders");
    assert!(Pixmap::decode_png(&png).is_ok());
}

fn assert_separated(renderer: &Renderer, row: &[&TextRun], right: i32) {
    let edge =
        |run: &TextRun| run.at.x + renderer.measure(&run.text, run.weight, f64::from(run.points));
    assert_eq!(row.len(), 2, "{row:?}");
    assert!(edge(row[0]) < row[1].at.x, "{row:?}");
    assert!(edge(row[1]) <= right, "{row:?}");
}

#[test]
fn oversized_range_and_return_values_shrink_instead_of_overlapping() {
    let renderer = renderer();
    let mut huge = parts(&[1.0e39, 1.0e40]);
    huge.returns = PeriodReturns {
        week: Some(1.0e30),
        month: Some(-1.0e30),
        quarter: Some(1.0e30),
        year: None,
    };
    let ops = renderer.layout(&snapshot(huge));
    let row = |y: i32| -> Vec<&TextRun> { text_runs(&ops).filter(|run| run.at.y == y).collect() };
    assert_separated(&renderer, &row(250), 832);
    for y in [300, 338, 376] {
        assert_separated(&renderer, &row(y), 290);
    }
}

#[test]
fn embedded_fonts_cover_card_labels_and_alias_names() {
    let rulepack: serde_json::Value = serde_json::from_slice(RULEPACK).expect("rulepack is JSON");
    let mut text = format!("{REQUIRED_GLYPHS}{CARD_LABELS}");
    for state in MarketState::ALL {
        text.push_str(state.label());
    }
    for rule in rulepack["rules"].as_array().expect("rulepack rules") {
        text.push_str(rule["name"].as_str().expect("rule name"));
    }
    let renderer = renderer();
    for weight in [Weight::Regular, Weight::SemiBold] {
        let mut missing = renderer.missing_glyphs(weight, &text);
        missing.sort_unstable();
        missing.dedup();
        assert!(missing.is_empty(), "{weight:?} lacks {missing:?}");
    }
}
