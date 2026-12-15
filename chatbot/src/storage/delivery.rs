use sqlitedb::rusqlite::{self, params};

use super::statedb::Tx;

pub const CLEAR_REPLY: &str = include_str!("delivery/clear_reply.sql");
pub const STORE_CURSOR: &str = include_str!("delivery/store_cursor.sql");
pub const REBASE_CURSOR: &str = include_str!("delivery/rebase_cursor.sql");
const CONFIRMATION: &str = include_str!("delivery/read_confirmation.sql");
const APPLY: &str = include_str!("delivery/apply_delivery.sql");

pub fn apply_summary(tx: &Tx<'_>, id: &str) -> rusqlite::Result<()> {
    let (room, user, thread, cursor, operation, current) =
        tx.query_row(CONFIRMATION, [id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
    if current {
        let sql = match operation.as_str() {
            "advance" => STORE_CURSOR,
            "rebase" => REBASE_CURSOR,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        let stored = tx.execute(sql, params![room, user, thread, cursor, tx.now_ms()])?;
        if stored != 1 {
            return Err(rusqlite::Error::StatementChangedRows(stored));
        }
    }
    let applied = tx.execute(APPLY, params![id, tx.now_ms()])?;
    if applied != 1 {
        return Err(rusqlite::Error::StatementChangedRows(applied));
    }
    Ok(())
}
