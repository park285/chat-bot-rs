use sqlitedb::rusqlite::params;

use super::error::ContextError;
use super::queries::{
    CATALOG_ACTIVATE, CATALOG_DROP_EXPIRED, CATALOG_EXTEND_ACTIVE, CATALOG_TOUCH_OWNER,
    CATALOG_TRIM_INDEX, CATALOG_UPSERT_INDEX,
};
use chatbot_state::storage::statedb::Tx;

pub const CATALOG_SESSIONS_PER_OWNER: i64 = 200;

#[derive(Clone, Copy, Debug)]
pub struct CatalogTouch<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
    pub session_id: &'a str,
    pub activity: f64,
    pub ttl_ms: i64,
    pub activate: bool,
}

pub fn touch_session_catalog(tx: &Tx<'_>, touch: &CatalogTouch<'_>) -> Result<bool, ContextError> {
    if touch.ttl_ms <= 0 {
        return Err(ContextError::CatalogExpiry);
    }
    let owner = params![touch.room_id, touch.user_id, touch.session_id];
    let allowed: bool = tx
        .query_row(CATALOG_TOUCH_OWNER, owner, |row| row.get(0))
        .map_err(|source| ContextError::sql(&source))?;
    if !allowed {
        return Ok(false);
    }
    let now = tx.now_ms();
    let expires_at = now.saturating_add(touch.ttl_ms);
    let (room, user, session) = (touch.room_id, touch.user_id, touch.session_id);
    let run = |sql: &str, args: &[&dyn sqlitedb::rusqlite::ToSql]| {
        tx.execute(sql, args)
            .map(drop)
            .map_err(|source| ContextError::sql(&source))
    };
    run(CATALOG_DROP_EXPIRED, params![room, user, now])?;
    run(
        CATALOG_UPSERT_INDEX,
        params![room, user, session, touch.activity, touch.activate],
    )?;
    run(
        CATALOG_TRIM_INDEX,
        params![room, user, session, CATALOG_SESSIONS_PER_OWNER - 1],
    )?;
    if touch.activate {
        run(CATALOG_ACTIVATE, params![room, user, session, expires_at])?;
    } else {
        run(
            CATALOG_EXTEND_ACTIVE,
            params![room, user, session, expires_at, now],
        )?;
    }
    Ok(true)
}
