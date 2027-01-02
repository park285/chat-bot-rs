use sqlitedb::rusqlite::{OptionalExtension, params};

use super::super::codec::{SegmentRecord, decode_turn, encode, encode_segment, encode_state};
use super::super::memtypes::{CanonicalState, Patch, RecentMeta, StateMeta, Timestamp, Turn};
use super::error::ContextError;
use super::load::{MetaKey, read_meta};
use super::parts::{refresh_expiry, save_json_part, save_part};
use super::queries::{
    COMMIT_COMPACTION, DELETE_COMPACTED_ITEMS, DELETE_COMPACTED_PARTS, INSERT_SEGMENT,
    TRIM_SEGMENTS, VERIFY_COMPACTION_PREFIX,
};
use chatbot_state::storage::statedb::Tx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitParams {
    pub sid: String,
    pub new_state_json: String,
    pub state_hash: String,
    pub next_summary_version: i64,
    pub next_segment_seq: i64,
    pub batch_turns: i64,
    pub batch_exchanges: i64,
    pub compacted_replay_tokens: i64,
    pub expected_first_raw_json: String,
    pub expected_last_raw_json: String,
    pub from_turn_id: i64,
    pub to_turn_id: i64,
    pub from_exchange_id: i64,
    pub to_exchange_id: i64,
    pub patch_json: String,
    pub segment_summary: String,
    pub ttl_seconds: i64,
    pub segments_max_len: i64,
}

impl CommitParams {
    pub(super) const fn check(&self) -> Result<(), ContextError> {
        if self.batch_turns <= 0
            || self.batch_turns % 2 != 0
            || self.batch_exchanges != self.batch_turns / 2
            || self.segments_max_len <= 0
            || self.compacted_replay_tokens < 0
        {
            return Err(ContextError::RecentTooShort);
        }
        Ok(())
    }
}

pub const SEGMENTS_MAX_LEN: i64 = 256;

#[derive(Clone, Copy, Debug)]
pub struct CompactedBatch<'a> {
    pub sid: &'a str,
    pub state_meta: &'a StateMeta,
    pub prefix: &'a [Turn],
    pub replay: i64,
    pub patch: &'a Patch,
    pub next_state: &'a CanonicalState,
    pub ttl_seconds: i64,
}

impl CommitParams {
    pub fn compacted(batch: &CompactedBatch<'_>) -> Result<Self, ContextError> {
        let (Some(first), Some(last)) = (batch.prefix.first(), batch.prefix.last()) else {
            return Err(ContextError::RecentTooShort);
        };
        let unsupported = |_| ContextError::Unsupported;
        let (new_state_json, state_hash) = encode_state(batch.next_state).map_err(unsupported)?;
        Ok(Self {
            sid: batch.sid.to_owned(),
            new_state_json,
            state_hash,
            next_summary_version: batch.state_meta.summary_version.wrapping_add(1),
            next_segment_seq: batch.state_meta.segment_seq.wrapping_add(1),
            batch_turns: i64::try_from(batch.prefix.len()).unwrap_or(i64::MAX),
            batch_exchanges: exchange_groups(batch.prefix),
            compacted_replay_tokens: batch.replay,
            expected_first_raw_json: encode(first).map_err(unsupported)?,
            expected_last_raw_json: encode(last).map_err(unsupported)?,
            from_turn_id: first.turn_id,
            to_turn_id: last.turn_id,
            from_exchange_id: first.exchange_id,
            to_exchange_id: last.exchange_id,
            patch_json: encode(batch.patch).map_err(unsupported)?,
            segment_summary: batch.patch.segment_summary.clone(),
            ttl_seconds: batch.ttl_seconds,
            segments_max_len: SEGMENTS_MAX_LEN,
        })
    }
}

fn exchange_groups(turns: &[Turn]) -> i64 {
    let starts = turns
        .array_windows()
        .filter(|[earlier, later]| earlier.exchange_id != later.exchange_id)
        .count();
    i64::try_from(starts + usize::from(!turns.is_empty())).unwrap_or(i64::MAX)
}

type PrefixRow = (i64, String, i64, String);

pub(super) fn commit(tx: &Tx<'_>, params: &CommitParams) -> Result<(), ContextError> {
    let owner: bool = tx
        .query_row(COMMIT_COMPACTION, params![params.sid], |row| row.get(0))
        .map_err(|source| ContextError::sql(&source))?;
    if !owner {
        return Err(ContextError::Owner);
    }
    verify_prefix(tx, params)?;
    apply(tx, params)
}

fn verify_prefix(tx: &Tx<'_>, params: &CommitParams) -> Result<(), ContextError> {
    let args = params![params.sid, params.batch_turns - 1];
    let row: Option<PrefixRow> = tx
        .query_row(VERIFY_COMPACTION_PREFIX, args, |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()
        .map_err(|source| ContextError::sql(&source))?;
    let Some((from, first, to, last)) = row else {
        return Err(ContextError::RecentTooShort);
    };
    if from != params.from_turn_id || !matches(&first, &params.expected_first_raw_json) {
        return Err(ContextError::PrefixFirstMismatch);
    }
    if to != params.to_turn_id || !matches(&last, &params.expected_last_raw_json) {
        return Err(ContextError::PrefixLastMismatch);
    }
    Ok(())
}

fn matches(stored: &str, expected: &str) -> bool {
    decode_turn(stored)
        .ok()
        .and_then(|turn| encode(&turn).ok())
        .is_some_and(|canonical| canonical == expected)
}

fn locked<'a>(tx: &Tx<'_>, sid: &'a str, part: &'a str) -> MetaKey<'a> {
    MetaKey {
        sid,
        part,
        locked: true,
        now_ms: tx.now_ms(),
    }
}

fn compacted_recent(tx: &Tx<'_>, params: &CommitParams) -> Result<RecentMeta, ContextError> {
    let mut recent: RecentMeta =
        read_meta(tx, locked(tx, &params.sid, "recent_meta"))?.ok_or(ContextError::Unsupported)?;
    recent.recent_turns_exact = recent.recent_turns_exact.wrapping_sub(params.batch_turns);
    recent.recent_exchanges_exact = recent
        .recent_exchanges_exact
        .wrapping_sub(params.batch_exchanges);
    recent.recent_replay_tokens_est = recent
        .recent_replay_tokens_est
        .wrapping_sub(params.compacted_replay_tokens);
    recent.overflow_flag = false;
    if recent.recent_turns_exact < 0
        || recent.recent_exchanges_exact < 0
        || recent.recent_replay_tokens_est < 0
    {
        return Err(ContextError::Unsupported);
    }
    Ok(recent)
}

fn apply(tx: &Tx<'_>, params: &CommitParams) -> Result<(), ContextError> {
    let previous: StateMeta = read_meta(tx, locked(tx, &params.sid, "meta"))?.unwrap_or_default();
    if previous.summary_version.wrapping_add(1) != params.next_summary_version
        || previous.segment_seq.wrapping_add(1) != params.next_segment_seq
    {
        return Err(ContextError::VersionMismatch);
    }
    let recent = compacted_recent(tx, params)?;
    let meta = StateMeta {
        summary_version: params.next_summary_version,
        segment_seq: params.next_segment_seq,
        last_compacted_turn_id: params.to_turn_id,
        last_compacted_exchange_id: params.to_exchange_id,
        state_hash: params.state_hash.clone(),
        updated_at: Timestamp::from(tx.now()).truncate_millis(),
    };
    save_part(tx, &params.sid, "state", &params.new_state_json)?;
    save_json_part(tx, &params.sid, "meta", &meta)?;
    save_json_part(tx, &params.sid, "recent_meta", &recent)?;
    save_segment(tx, params)?;
    tx.execute(
        DELETE_COMPACTED_ITEMS,
        params![params.sid, params.to_turn_id],
    )
    .map_err(|source| ContextError::sql(&source))?;
    if recent.recent_turns_exact == 0 {
        tx.execute(DELETE_COMPACTED_PARTS, params![params.sid])
            .map_err(|source| ContextError::sql(&source))?;
    }
    refresh_expiry(tx, &params.sid, params.ttl_seconds)
}

fn save_segment(tx: &Tx<'_>, params: &CommitParams) -> Result<(), ContextError> {
    save_part(tx, &params.sid, "segments", "")?;
    let record = encode_segment(&SegmentRecord {
        from_turn_id: params.from_turn_id,
        to_turn_id: params.to_turn_id,
        from_exchange_id: params.from_exchange_id,
        to_exchange_id: params.to_exchange_id,
        next_summary_version: params.next_summary_version,
        segment_summary: &params.segment_summary,
        patch_json: &params.patch_json,
        state_hash: &params.state_hash,
    })
    .map_err(|_| ContextError::Unsupported)?;
    let version = params.next_summary_version;
    tx.execute(
        INSERT_SEGMENT,
        params![params.sid, format!("v:{version}"), version, record],
    )
    .map_err(|source| ContextError::sql(&source))?;
    tx.execute(TRIM_SEGMENTS, params![params.sid, params.segments_max_len])
        .map(drop)
        .map_err(|source| ContextError::sql(&source))
}
