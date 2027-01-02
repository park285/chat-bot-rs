use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Position {
    pub(super) after_ms: i64,
    pub(super) after_id: i64,
    pub(super) before_ms: i64,
}

pub(super) const FIRST: Position = Position {
    after_ms: i64::MIN,
    after_id: 0,
    before_ms: i64::MAX,
};

#[derive(Default)]
pub(super) struct Positions {
    pub(super) expired: Mutex<Option<Position>>,
    pub(super) stale: Mutex<Option<Position>>,
}
