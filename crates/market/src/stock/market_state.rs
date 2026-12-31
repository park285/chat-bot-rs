use thiserror::Error;
use time::OffsetDateTime;

use super::data::TradingSession;

const KOREA_UTC_OFFSET_SECONDS: i32 = 9 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketState {
    BeforeOpen,
    Day,
    Pre,
    Regular,
    After,
    Closed,
}

impl MarketState {
    pub const ALL: [Self; 6] = [
        Self::BeforeOpen,
        Self::Day,
        Self::Pre,
        Self::Regular,
        Self::After,
        Self::Closed,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::BeforeOpen => "장 시작 전",
            Self::Day => "데이마켓",
            Self::Pre => "프리마켓",
            Self::Regular => "정규장",
            Self::After => "애프터마켓",
            Self::Closed => "장 종료",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SessionError {
    #[error("{} session range is invalid", .0.label())]
    InvalidRange(MarketState),
    #[error("{} session timezone is not KST", .0.label())]
    NotKst(MarketState),
    #[error("market session ranges overlap")]
    Overlap,
    #[error("market state falls between documented sessions")]
    Gap,
}

#[derive(Clone, Copy)]
struct Window {
    state: MarketState,
    start: OffsetDateTime,
    end: OffsetDateTime,
}

pub(super) type SessionSlot = (MarketState, Option<TradingSession>);

pub(super) fn state_at(
    at: OffsetDateTime,
    sessions: &[SessionSlot],
) -> Result<MarketState, SessionError> {
    let mut windows = sessions
        .iter()
        .filter_map(|(state, session)| session.map(|session| window(*state, session)))
        .collect::<Result<Vec<_>, _>>()?;
    windows.sort_by_key(|window| window.start);
    if windows
        .array_windows()
        .any(|[earlier, later]| later.start < earlier.end)
    {
        return Err(SessionError::Overlap);
    }
    let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
        return Ok(MarketState::Closed);
    };
    if let Some(open) = windows
        .iter()
        .find(|window| window.start <= at && at < window.end)
    {
        return Ok(open.state);
    }
    if at < first.start {
        return Ok(MarketState::BeforeOpen);
    }
    if at >= last.end {
        return Ok(MarketState::Closed);
    }
    Err(SessionError::Gap)
}

fn window(state: MarketState, session: TradingSession) -> Result<Window, SessionError> {
    let (Some(start), Some(end)) = (session.start, session.end) else {
        return Err(SessionError::InvalidRange(state));
    };
    if start >= end {
        return Err(SessionError::InvalidRange(state));
    }
    let kst = |time: OffsetDateTime| time.offset().whole_seconds() == KOREA_UTC_OFFSET_SECONDS;
    if !kst(start) || !kst(end) {
        return Err(SessionError::NotKst(state));
    }
    Ok(Window { state, start, end })
}
