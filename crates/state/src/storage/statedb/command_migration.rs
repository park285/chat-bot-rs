use chatbot_platform::errorchain::Chain;
use chatbot_platform::irisrequest::{LONG_TEXT_ERROR, client_request_id_for_canonical};
use sqlitedb::WriteOptions;

use super::{StateDb, Tx};

const CANDIDATES: &str = include_str!("queries/legacy_notice_candidates.sql");
const RESTORE: &str = include_str!("queries/restore_notice.sql");

fn notices(tx: &Tx<'_>) -> Result<Vec<i64>, sqlitedb::Error> {
    let mut query = tx.prepare(CANDIDATES)?;
    let mut rows = query.query([])?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next()? {
        let message: String = row.get(1)?;
        let stored: String = row.get(2)?;
        if client_request_id_for_canonical(&message, LONG_TEXT_ERROR, 0).as_ref() == Some(&stored) {
            ids.push(row.get(0)?);
        }
    }
    Ok(ids)
}

pub async fn restore_notices(db: &StateDb) -> Result<(), sqlitedb::Error> {
    db.write(
        WriteOptions::default(),
        |tx| -> Result<(), sqlitedb::Error> {
            for id in notices(tx)? {
                tx.execute(RESTORE, [id])?;
            }
            Ok(())
        },
    )
    .await
    .map_err(|error| {
        sqlitedb::Error::Migrations(format!(
            "restore pre-0009 long text receipts: {}",
            Chain(&error)
        ))
    })
}
