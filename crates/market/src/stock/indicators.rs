use time::OffsetDateTime;

pub(super) const RANGE_WINDOW: usize = 252;
const WEEK: usize = 5;
const MONTH: usize = 21;
const QUARTER: usize = 63;
const YEAR: usize = 252;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandlePoint {
    pub time: OffsetDateTime,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl CandlePoint {
    pub(super) const fn values(&self) -> [f64; 5] {
        [self.open, self.high, self.low, self.close, self.volume]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PeriodReturns {
    pub week: Option<f64>,
    pub month: Option<f64>,
    pub quarter: Option<f64>,
    pub year: Option<f64>,
}

impl PeriodReturns {
    pub(super) const fn values(&self) -> [Option<f64>; 4] {
        [self.week, self.month, self.quarter, self.year]
    }
}

pub(super) fn period_returns(current: f64, candles: &[CandlePoint]) -> PeriodReturns {
    PeriodReturns {
        week: interval_return(current, candles, WEEK),
        month: interval_return(current, candles, MONTH),
        quarter: interval_return(current, candles, QUARTER),
        year: interval_return(current, candles, YEAR),
    }
}

fn interval_return(current: f64, candles: &[CandlePoint], intervals: usize) -> Option<f64> {
    if current <= 0.0 || intervals == 0 || candles.len() <= intervals {
        return None;
    }
    let reference = candles[candles.len() - 1 - intervals].close;
    if reference <= 0.0 {
        return None;
    }
    let ratio = current / reference;
    Some((ratio - 1.0) * 100.0)
}

pub(super) fn price_range(candles: &[CandlePoint]) -> Option<(f64, f64)> {
    let window = &candles[candles.len().saturating_sub(RANGE_WINDOW)..];
    let first = window.first()?;
    Some(
        window[1..]
            .iter()
            .fold((first.high, first.low), |(high, low), candle| {
                (high.max(candle.high), low.min(candle.low))
            }),
    )
}
