mod legacy;

use chatbot_platform::errorchain::Chain;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;

use super::{StateDb, Tx};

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

fn transfer() -> Result<(&'static str, &'static str), sqlitedb::Error> {
    TRANSFER
        .split_once("/* fragment:finish */")
        .ok_or_else(|| error("legacy transfer SQL is incomplete"))
}

pub async fn prepare(db: &StateDb) -> Result<(), sqlitedb::Error> {
    db.write(WriteOptions::default(), |tx| {
        if !exists(tx, "draw_image_context")? {
            return Ok(());
        }
        let (prepare, _) = transfer()?;
        tx.execute_batch(prepare)?;
        tx.execute(include_str!("queries/clear_preserved_draw.sql"), [])?;
        preserve_live(tx)
    })
    .await
    .map_err(|failure| error(Chain(&failure)))
}

fn preserve_live(tx: &Tx<'_>) -> Result<(), sqlitedb::Error> {
    let mut statement = tx.prepare(
        "SELECT scope_id, owner_id, payload, stored_at, expires_at, valid_until
         FROM draw_image_context WHERE min(coalesce(expires_at, valid_until), valid_until) > ?1",
    )?;
    let mut rows = statement.query([tx.now_ms()])?;
    while let Some(row) = rows.next()? {
        let coordinates = legacy::Coordinates {
            scope_id: row.get_ref(0)?.as_blob().map_err(error)?,
            owner_id: row.get_ref(1)?.as_blob().map_err(error)?,
            stored_at: row.get(3)?,
        };
        let payload = row.get_ref(2)?.as_blob().map_err(error)?;
        let normalized = legacy::normalize(payload, &coordinates, tx.now()).map_err(error)?;
        tx.execute(
            INSERT,
            params![
                coordinates.scope_id,
                coordinates.owner_id,
                normalized.blob_id,
                normalized.image_data,
                normalized.mime_type,
                normalized.metadata,
                coordinates.stored_at,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, i64>(5)?
            ],
        )?;
    }
    Ok(())
}

fn verify_preserved(tx: &Tx<'_>) -> Result<(), sqlitedb::Error> {
    let mut statement = tx.prepare(
        "SELECT scope_id, owner_id, image_data, mime_type, metadata_json, stored_at, blob_id
         FROM chatbot_draw_context_0004",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let coordinates = legacy::Coordinates {
            scope_id: row.get_ref(0)?.as_blob().map_err(error)?,
            owner_id: row.get_ref(1)?.as_blob().map_err(error)?,
            stored_at: row.get(5)?,
        };
        let payload = legacy::Payload {
            image_data: row.get_ref(2)?.as_blob().map_err(error)?,
            mime_type: row.get_ref(3)?.as_str().map_err(error)?,
            metadata: row.get_ref(4)?.as_blob().map_err(error)?,
        };
        let blob_id = row.get_ref(6)?.as_blob().map_err(error)?;
        if payload.verified_id(&coordinates, tx.now()).map_err(error)? != blob_id {
            return Err(error("preserved blob identity differs"));
        }
    }
    Ok(())
}

pub async fn restore(db: &StateDb) -> Result<(), sqlitedb::Error> {
    db.write(
        WriteOptions::default(),
        |tx| -> Result<(), sqlitedb::Error> {
            if !exists(tx, STAGING)? {
                return Ok(());
            }
            verify_preserved(tx)?;
            tx.execute_batch(RESTORE)?;
            let mismatch: bool = tx.query_row(DIFFERENCES, [], |row| row.get(0))?;
            if mismatch {
                return Err(error("restored rows differ"));
            }
            let (_, finish) = transfer()?;
            tx.execute_batch(finish)?;
            Ok(())
        },
    )
    .await
    .map_err(|failure| error(Chain(&failure)))
}
