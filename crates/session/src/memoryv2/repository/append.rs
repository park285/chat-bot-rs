use sqlitedb::rusqlite::params;

use super::super::budget::estimate_tokens;
use super::super::codec::{decode, encode};
use super::super::memtypes::{RecentMeta, RequestUsage, Role, Timestamp, Turn, exact_f64};
use super::catalog::{CatalogTouch, touch_session_catalog};
use super::error::ContextError;
use super::load::{Window, matches_window, valid_recent_counters};
use super::queries::{INSERT_APPLIED_EXCHANGE, INSERT_RECENT_ITEMS, READ_APPEND_WINDOW};
use super::{AppendParams, refresh_expiry, save_json_part, save_part};
use chatbot_state::storage::statedb::Tx;

struct WindowRow {
    owner: bool,
    applied: bool,
    raw: Option<String>,
    window: Window,
}

fn read_window(tx: &Tx<'_>, params: &AppendParams) -> Result<Option<RecentMeta>, ContextError> {
    let args = params![
        params.sid,
        params.room_id,
        params.user_id,
        params.idempotency_key
    ];
    let row = tx
        .query_row(READ_APPEND_WINDOW, args, |row| {
            Ok(WindowRow {
                owner: row.get(0)?,
                applied: row.get(1)?,
                raw: row.get(2)?,
                window: Window {
                    recent: row.get(3)?,
                    compact_parts: row.get(4)?,
                    first: row.get(5)?,
                    last: row.get(6)?,
                },
            })
        })
        .map_err(|source| ContextError::sql(&source))?;
    if !row.owner {
        return Err(ContextError::Owner);
    }
    if row.applied {
        return Ok(None);
    }
    let Some(raw) = row.raw else {
        if row.window.recent || row.window.compact_parts != 0 {
            return Err(ContextError::Unsupported);
        }
        return Ok(Some(RecentMeta::default()));
    };
    decode::<RecentMeta>(&raw)
        .ok()
        .filter(|meta| valid_recent_counters(meta) && matches_window(meta, row.window))
        .map(Some)
        .ok_or(ContextError::Unsupported)
}

fn exchange_turns(meta: &RecentMeta, params: &AppendParams, now: Timestamp) -> [Turn; 2] {
    let exchange_id = meta.exchange_seq.wrapping_add(1);
    let assistant_persona = params
        .persona
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let turn = |offset: i64, role: Role, content: &str, persona: Option<String>| Turn {
        turn_id: meta.turn_seq.wrapping_add(offset),
        exchange_id,
        role,
        content: content.to_owned(),
        created_at: now,
        replay_tokens_est: estimate_tokens(content),
        persona,
    };
    [
        turn(1, Role::User, &params.prompt, None),
        turn(2, Role::Assistant, &params.answer, assistant_persona),
    ]
}

const fn valid_pair(meta: &RecentMeta, pair: &[Turn; 2], usage: &RequestUsage) -> bool {
    let [user, assist] = pair;
    meta.turn_seq <= i64::MAX - 2
        && usage.input_tokens >= 0
        && usage.output_tokens >= 0
        && usage.cached_input >= 0
        && user.replay_tokens_est >= 0
        && assist.replay_tokens_est >= 0
        && user.replay_tokens_est
            <= i64::MAX
                .wrapping_sub(meta.recent_replay_tokens_est)
                .wrapping_sub(assist.replay_tokens_est)
}

fn advance(meta: &mut RecentMeta, pair: &[Turn; 2], params: &AppendParams) {
    let [user, assist] = pair;
    meta.turn_seq = assist.turn_id;
    meta.exchange_seq = assist.exchange_id;
    meta.recent_turns_exact = meta.recent_turns_exact.wrapping_add(2);
    meta.recent_exchanges_exact = meta.recent_exchanges_exact.wrapping_add(1);
    meta.recent_replay_tokens_est = meta.recent_replay_tokens_est.wrapping_add(
        user.replay_tokens_est
            .wrapping_add(assist.replay_tokens_est),
    );
    meta.last_request_input_tokens = params.usage.input_tokens;
    meta.last_request_output_tokens = params.usage.output_tokens;
    meta.last_request_cached_input_tokens = params.usage.cached_input;
    meta.last_model.clone_from(&params.model);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Receipt {
    Exchange,
    Turn,
}

pub(super) fn append(
    tx: &Tx<'_>,
    params: &AppendParams,
    ceiling: i64,
    receipt: Receipt,
) -> Result<bool, ContextError> {
    let Some(mut meta) = read_window(tx, params)? else {
        return Ok(false);
    };
    let now = Timestamp::from(tx.now());
    let pair = exchange_turns(&meta, params, now);
    if !valid_pair(&meta, &pair, &params.usage) {
        return Err(ContextError::Unsupported);
    }
    let unsupported = |_| ContextError::Unsupported;
    let user_json = encode(&pair[0]).map_err(unsupported)?;
    let assist_json = encode(&pair[1]).map_err(unsupported)?;
    advance(&mut meta, &pair, params);
    meta.updated_at = now.truncate_millis();
    meta.overflow_flag = meta.overflow_flag || meta.recent_turns_exact > ceiling;
    save_json_part(tx, &params.sid, "recent_meta", &meta)?;
    save_part(tx, &params.sid, "recent", "")?;
    let [user, assist] = &pair;
    let items = params![
        params.sid,
        user.turn_id.to_string(),
        user.turn_id,
        user_json,
        assist.turn_id.to_string(),
        assist.turn_id,
        assist_json
    ];
    tx.execute(INSERT_RECENT_ITEMS, items)
        .map_err(|source| ContextError::sql(&source))?;
    if receipt == Receipt::Exchange {
        record_applied(tx, params)?;
    }
    finish(tx, params, now)?;
    Ok(true)
}

fn record_applied(tx: &Tx<'_>, params: &AppendParams) -> Result<(), ContextError> {
    if params.idempotency_key.is_empty() {
        return Ok(());
    }
    save_part(tx, &params.sid, "applied_exchanges", "")?;
    tx.execute(
        INSERT_APPLIED_EXCHANGE,
        params![params.sid, params.idempotency_key],
    )
    .map(drop)
    .map_err(|source| ContextError::sql(&source))
}

fn finish(tx: &Tx<'_>, params: &AppendParams, now: Timestamp) -> Result<(), ContextError> {
    refresh_expiry(tx, &params.sid, params.ttl_seconds)?;
    let touch = CatalogTouch {
        room_id: &params.room_id,
        user_id: &params.user_id,
        session_id: &params.sid,
        activity: exact_f64(now.unix_seconds()),
        ttl_ms: params.ttl_seconds.saturating_mul(1000),
        activate: false,
    };
    if touch_session_catalog(tx, &touch)? {
        Ok(())
    } else {
        Err(ContextError::Owner)
    }
}
