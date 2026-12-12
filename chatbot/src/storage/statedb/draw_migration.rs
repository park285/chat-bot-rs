use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;

use super::{StateDb, Tx};
use crate::bot::draw::migration;
use crate::platform::errorchain::Chain;

const STAGING: &str = "chatbot_draw_context_0004";
const TRANSFER: &str = include_str!("draw_migration/migrations/0000_legacy_transfer.sql");
const INSERT: &str = include_str!("queries/insert_preserved_draw.sql");
const RESTORE: &str = include_str!("queries/restore_preserved_draw.sql");
const DIFFERENCES: &str = include_str!("queries/check_preserved_draw.sql");

fn error(error: impl std::fmt::Display) -> sqlitedb::Error {
    sqlitedb::Error::Migrations(format!("preserve pre-0004 draw context: {error}"))
}

fn exists(tx: &Tx<'_>, table: &str) -> Result<bool, sqlitedb::Error> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub async fn prepare(db: &StateDb) -> Result<(), sqlitedb::Error> {
    db.write(WriteOptions::default(), |tx| -> Result<(), sqlitedb::Error> {
        if !exists(tx, "draw_image_context")? { return Ok(()); }
        let (prepare, _) = TRANSFER.split_once("/* fragment:finish */").ok_or_else(|| error("legacy transfer SQL is incomplete"))?;
        tx.execute_batch(prepare)?;
        tx.execute(include_str!("queries/clear_preserved_draw.sql"), [])?;
        let mut rows = tx.prepare("SELECT scope_id, owner_id, payload, stored_at, expires_at, valid_until FROM draw_image_context WHERE min(coalesce(expires_at, valid_until), valid_until) > ?1")?;
        let mut rows = rows.query([tx.now_ms()])?;
        while let Some(row) = rows.next()? {
            let scope: Vec<u8> = row.get(0)?;
            let owner: Vec<u8> = row.get(1)?;
            let payload: Vec<u8> = row.get(2)?;
            let stored: i64 = row.get(3)?;
            let expires: Option<i64> = row.get(4)?;
            let valid: i64 = row.get(5)?;
            let normalized = migration::normalize(&payload, &migration::Coordinates { scope_id: &scope, owner_id: &owner, stored_at: stored }, tx.now()).map_err(error)?;
            tx.execute(INSERT, params![scope, owner, normalized.blob_id, normalized.image_data, normalized.mime_type, normalized.metadata, stored, expires, valid])?;
        }
        Ok(())
    }).await.map_err(|failure| error(Chain(&failure)))
}

pub async fn restore(db: &StateDb) -> Result<(), sqlitedb::Error> {
    db.write(WriteOptions::default(), |tx| -> Result<(), sqlitedb::Error> {
        if !exists(tx, STAGING)? { return Ok(()); }
        let mut rows = tx.prepare("SELECT scope_id, owner_id, image_data, mime_type, metadata_json, stored_at, blob_id FROM chatbot_draw_context_0004")?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let scope: Vec<u8> = row.get(0)?;
            let owner: Vec<u8> = row.get(1)?;
            let normalized = migration::Normalized {
                image_data: row.get(2)?, mime_type: row.get(3)?, metadata: row.get(4)?,
                blob_id: row.get::<_, Vec<u8>>(6)?.try_into().map_err(|_| error("invalid preserved blob ID"))?,
            };
            let coordinates = migration::Coordinates { scope_id: &scope, owner_id: &owner, stored_at: row.get(5)? };
            normalized.validate(&coordinates, tx.now()).map_err(error)?;
        }
        drop(rows);
        tx.execute_batch(RESTORE)?;
        let mismatch: bool = tx.query_row(DIFFERENCES, [], |row| row.get(0))?;
        if mismatch { return Err(error("restored rows differ")); }
        let (_, finish) = TRANSFER.split_once("/* fragment:finish */").ok_or_else(|| error("legacy transfer SQL is incomplete"))?;
        tx.execute_batch(finish)?;
        Ok(())
    }).await.map_err(|failure| error(Chain(&failure)))
}
