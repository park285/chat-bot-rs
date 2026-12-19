use std::time::SystemTime;

use serde::de::DeserializeOwned;
use sqlitedb::rusqlite::{Connection, OptionalExtension, params};

use super::super::codec::{decode, decode_turn};
use super::super::memtypes::{CanonicalState, RecentMeta, Role, Snapshot, StateMeta, Turn};
use super::error::ContextError;
use super::queries::{LOAD_SESSION_CONTEXT, READ_META};
use chatbot_state::storage::statedb::unix_ms;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) recent: bool,
    pub(super) compact_parts: i64,
    pub(super) first: i64,
    pub(super) last: i64,
}

pub(super) const fn valid_recent_counters(meta: &RecentMeta) -> bool {
    meta.turn_seq > 0
        && meta.turn_seq % 2 == 0
        && meta.exchange_seq == meta.turn_seq / 2
        && meta.recent_turns_exact >= 0
        && meta.recent_turns_exact <= meta.turn_seq
        && meta.recent_turns_exact % 2 == 0
        && meta.recent_exchanges_exact == meta.recent_turns_exact / 2
        && meta.recent_replay_tokens_est >= 0
        && meta.last_request_input_tokens >= 0
        && meta.last_request_output_tokens >= 0
        && meta.last_request_cached_input_tokens >= 0
}

pub(super) const fn matches_window(meta: &RecentMeta, window: Window) -> bool {
    let compacted = meta.turn_seq.wrapping_sub(meta.recent_turns_exact);
    if (compacted == 0 && window.compact_parts != 0) || (compacted > 0 && window.compact_parts != 3)
    {
        return false;
    }
    if meta.recent_turns_exact == 0 {
        return !window.recent && window.first == 0 && window.last == 0;
    }
    window.recent && window.first == compacted.wrapping_add(1) && window.last == meta.turn_seq
}

#[derive(Default)]
struct TurnWindow {
    turns: i64,
    replay: i64,
    exchanges: i64,
    last_turn: i64,
}

impl TurnWindow {
    fn fits(&self, turn: &Turn) -> bool {
        turn.turn_id > 0
            && turn.exchange_id == (turn.turn_id - 1) / 2 + 1
            && !turn.created_at.is_zero()
            && turn.replay_tokens_est >= 0
            && turn.replay_tokens_est <= i64::MAX.wrapping_sub(self.replay)
            && (self.turns == 0 || turn.turn_id == self.last_turn.wrapping_add(1))
    }

    fn accept(&mut self, raw: &str) -> Result<Turn, ContextError> {
        let turn = decode_turn(raw).map_err(|_| ContextError::Unsupported)?;
        let opens = self.turns % 2 == 0;
        let ordered = if opens {
            turn.role == Role::User && turn.turn_id % 2 == 1
        } else {
            turn.role == Role::Assistant
        };
        if !self.fits(&turn) || !ordered {
            return Err(ContextError::Unsupported);
        }
        self.exchanges += i64::from(opens);
        self.last_turn = turn.turn_id;
        self.turns += 1;
        self.replay = self.replay.wrapping_add(turn.replay_tokens_est);
        Ok(turn)
    }
}

#[derive(Default)]
struct SnapshotRead {
    snapshot: Snapshot,
    tail: TurnWindow,
    compact_parts: i64,
    recent_meta: bool,
}

fn decode_part<T: DeserializeOwned + Default>(body: Option<&str>) -> Result<T, ContextError> {
    body.and_then(|raw| decode(raw).ok())
        .ok_or(ContextError::Unsupported)
}

impl SnapshotRead {
    fn accept(&mut self, part: &str, body: Option<&str>, ordinal: i64) -> Result<(), ContextError> {
        match part {
            "tombstone" => return Err(ContextError::Owner),
            "state" => {
                self.compact_parts += 1;
                let state: CanonicalState = decode_part(body)?;
                if state.schema_version != 1 {
                    return Err(ContextError::Unsupported);
                }
                self.snapshot.state = state;
            }
            "meta" => {
                self.compact_parts += 1;
                self.snapshot.state_meta = decode_part::<StateMeta>(body)?;
            }
            "segments" => self.compact_parts += 1,
            "recent_meta" => {
                self.recent_meta = true;
                self.snapshot.recent_meta = decode_part(body)?;
            }
            "recent" => {
                let turn = self.tail.accept(body.ok_or(ContextError::Unsupported)?)?;
                if ordinal != turn.turn_id {
                    return Err(ContextError::Unsupported);
                }
                self.snapshot.recent.push(turn);
            }
            _ => {}
        }
        Ok(())
    }

    fn valid(&self) -> bool {
        if !self.recent_meta {
            return self.tail.turns == 0 && self.compact_parts == 0;
        }
        let meta = &self.snapshot.recent_meta;
        let counted = valid_recent_counters(meta)
            && self.tail.turns == meta.recent_turns_exact
            && self.tail.replay == meta.recent_replay_tokens_est;
        let window = Window {
            recent: !self.snapshot.recent.is_empty(),
            compact_parts: self.compact_parts,
            first: self.snapshot.recent.first().map_or(0, |turn| turn.turn_id),
            last: self.tail.last_turn,
        };
        let state = &self.snapshot.state_meta;
        counted
            && matches_window(meta, window)
            && state.last_compacted_turn_id == meta.turn_seq.wrapping_sub(self.tail.turns)
            && state.last_compacted_exchange_id
                == meta.exchange_seq.wrapping_sub(self.tail.exchanges)
    }

    fn finish(mut self) -> Result<Snapshot, ContextError> {
        if !self.valid() {
            return Err(ContextError::Unsupported);
        }
        if self.recent_meta && self.compact_parts == 0 {
            self.snapshot.state.schema_version = 1;
        }
        Ok(self.snapshot)
    }
}

pub(super) fn load(connection: &Connection, sid: &str) -> Result<Snapshot, ContextError> {
    let sql = |source| ContextError::sql(&source);
    let mut statement = connection
        .prepare_cached(LOAD_SESSION_CONTEXT)
        .map_err(sql)?;
    let mut rows = statement
        .query(params![sid, unix_ms(SystemTime::now())])
        .map_err(sql)?;
    let mut read = SnapshotRead::default();
    while let Some(row) = rows.next().map_err(sql)? {
        let part: String = row.get(0).map_err(sql)?;
        let body: Option<String> = row.get(1).map_err(sql)?;
        let ordinal: i64 = row.get(2).map_err(sql)?;
        read.accept(&part, body.as_deref(), ordinal)?;
    }
    read.finish()
}

#[derive(Clone, Copy)]
pub(super) struct MetaKey<'a> {
    pub(super) sid: &'a str,
    pub(super) part: &'a str,
    pub(super) locked: bool,
    pub(super) now_ms: i64,
}

pub(super) fn read_meta<T: DeserializeOwned + Default>(
    connection: &Connection,
    key: MetaKey<'_>,
) -> Result<Option<T>, ContextError> {
    let raw: Option<String> = connection
        .query_row(
            READ_META,
            params![key.sid, key.part, key.locked, key.now_ms],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| ContextError::sql(&source))?;
    raw.map(|raw| decode(&raw).map_err(|_| ContextError::Unsupported))
        .transpose()
}

pub(super) fn load_recent_meta(
    connection: &Connection,
    sid: &str,
) -> Result<RecentMeta, ContextError> {
    let key = MetaKey {
        sid,
        part: "recent_meta",
        locked: false,
        now_ms: unix_ms(SystemTime::now()),
    };
    match read_meta::<RecentMeta>(connection, key)? {
        Some(meta) if !valid_recent_counters(&meta) => Err(ContextError::Unsupported),
        meta => Ok(meta.unwrap_or_default()),
    }
}

pub(super) fn budget_metadata(
    connection: &Connection,
    sid: &str,
) -> Result<(RecentMeta, i64), ContextError> {
    let (recent, state) = connection
        .query_row(
            super::queries::READ_BUDGET_METADATA,
            params![sid, unix_ms(SystemTime::now())],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .map_err(|source| ContextError::sql(&source))?;
    let Some(recent) = recent else {
        return if state.is_some() {
            Err(ContextError::Unsupported)
        } else {
            Ok((RecentMeta::default(), 0))
        };
    };
    let recent = decode_part::<RecentMeta>(Some(&recent))?;
    if !valid_recent_counters(&recent) {
        return Err(ContextError::Unsupported);
    }
    let revision = state
        .as_deref()
        .map(|body| decode_part::<StateMeta>(Some(body)))
        .transpose()?
        .map_or(0, |meta| meta.summary_version);
    Ok((recent, revision))
}
