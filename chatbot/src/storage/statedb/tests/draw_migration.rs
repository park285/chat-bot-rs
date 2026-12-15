use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64ct::{Base64, Encoding};
use sqlitedb::rusqlite::params;
use sqlitedb::{Db, DbPath, WriteOptions};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::super::{StateDb, draw_migration, migrations, options, unix_ms};
use crate::bot::draw::StateStore;
use crate::bot::types::MessageContext;
use crate::platform::digest::sha256;

struct Legacy {
    directory: tempfile::TempDir,
    path: std::path::PathBuf,
    db: StateDb,
    meta: MessageContext,
    stored: i64,
    expires: i64,
}

impl Legacy {
    async fn open(invalid: bool) -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("state").join("bot.db");
        let db = Db::open(DbPath::try_from(path.as_path()).expect("path"), options())
            .await
            .expect("open");
        db.migrate(&migrations()[..3])
            .await
            .expect("old migrations");
        let db = StateDb::tracking(db);
        let now = SystemTime::now();
        let stored = unix_ms(now);
        let expires = unix_ms(now + Duration::from_hours(1));
        let stamp = OffsetDateTime::from(now).format(&Rfc3339).expect("time");
        let meta = MessageContext {
            room_id: "room".into(),
            user_id: "user".into(),
            observed_thread_id: "anchor".into(),
            room_type: "O".into(),
            ..MessageContext::default()
        };
        let keys = [
            b"bot:draw:state:{room:user}:thread:anchor:user",
            b"bot:draw:state:{room:user}:anchor:anchor:user",
        ];
        let payload = serde_json::to_vec(&serde_json::json!({"prompt":"old image", "image":{"data": if invalid { "?".to_owned() } else { Base64::encode_string(b"old image bytes") }, "mimeType":"image/png"}, "editCount":2, "meta":{"roomId":"room","userId":"user","observedThreadId":"anchor","roomType":"O"}, "storedAt":stamp})).expect("payload");
        db.write(WriteOptions::default(), move |tx| {
            for key in keys {
                tx.execute("INSERT INTO draw_image_context (scope_id, owner_id, payload, stored_at, expires_at, valid_until) VALUES (?1, ?2, ?3, ?4, ?5, ?5)", params![sha256(key), sha256(b"user"), payload, stored, expires])?;
            }
            tx.execute("INSERT INTO draw_image_context (scope_id, owner_id, payload, stored_at, expires_at, valid_until) VALUES (?1, ?2, x'00', ?3, ?4, ?4)", params![[9_u8;32], sha256(b"user"), stored, stored - 1])?;
            Ok::<_, sqlitedb::Error>(())
        }).await.expect("seed");
        Self {
            directory,
            path,
            db,
            meta,
            stored,
            expires,
        }
    }

    async fn verify(&self, db: StateDb) {
        let stored = self.stored;
        let expires = self.expires;
        db.read(move |connection| {
            let blobs: i64 = connection.query_row("SELECT count(*) FROM draw_image_blobs", [], |row| row.get(0))?;
            let scopes: i64 = connection.query_row("SELECT count(*) FROM draw_image_scopes WHERE owner_id = ?1 AND stored_at = ?2 AND expires_at = ?3 AND valid_until = ?3", params![sha256(b"user"), stored, expires], |row| row.get(0))?;
            assert_eq!((blobs, scopes), (1, 2));
            let staging: i64 = connection.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'chatbot_draw_context_0004'", [], |row| row.get(0))?;
            assert_eq!(staging, 0);
            Ok::<_, sqlitedb::Error>(())
        }).await.expect("verify");
        let db = Arc::new(db);
        let image = StateStore::new(Arc::clone(&db))
            .get(&self.meta)
            .await
            .expect("read image")
            .expect("preserved");
        assert_eq!(image.image.data.as_ref(), b"old image bytes");
        assert_eq!(image.edit_count, 2);
        assert_eq!(image.prompt, "old image");
        db.close().await.expect("close");
        assert!(self.directory.path().exists());
    }
}

#[tokio::test]
async fn unexpired_legacy_images_keep_both_scopes_and_survive_reopening() {
    let legacy = Legacy::open(false).await;
    legacy.db.close().await.expect("close old");
    legacy
        .verify(StateDb::open(legacy.path.clone()).await.expect("upgrade"))
        .await;
    legacy
        .verify(StateDb::open(legacy.path.clone()).await.expect("reopen"))
        .await;
}

#[tokio::test]
async fn malformed_live_legacy_payload_keeps_original_rows_and_migration_ledger() {
    let legacy = Legacy::open(true).await;
    assert!(draw_migration::prepare(&legacy.db).await.is_err());
    legacy
        .db
        .read(|connection| {
            assert_eq!(
                connection.query_row::<i64, _, _>(
                    "SELECT count(*) FROM draw_image_context",
                    [],
                    |row| row.get(0)
                )?,
                3
            );
            assert_eq!(
                connection.query_row::<i64, _, _>(
                    "SELECT count(*) FROM sqlitedb_migrations",
                    [],
                    |row| row.get(0)
                )?,
                3
            );
            Ok::<_, sqlitedb::Error>(())
        })
        .await
        .expect("original rows");
    legacy.db.close().await.expect("close");
}

#[tokio::test]
async fn startup_resumes_the_preserved_images_after_migration_committed_before_restore() {
    let mut legacy = Legacy::open(false).await;
    legacy.db = legacy
        .db
        .upgrade(&migrations(), draw_migration::prepare, async |_| Ok(()))
        .await
        .expect("preserve and migrate");
    legacy.db.close().await.expect("interrupt before restore");
    legacy
        .verify(StateDb::open(legacy.path.clone()).await.expect("resume"))
        .await;
}

#[tokio::test]
async fn changed_preserved_bytes_do_not_partially_restore_images_or_drop_staging() {
    let mut legacy = Legacy::open(false).await;
    legacy.db = legacy
        .db
        .upgrade(&migrations(), draw_migration::prepare, async |_| Ok(()))
        .await
        .expect("preserve and migrate");
    legacy.db.write(WriteOptions::default(), |tx| {
        tx.execute("UPDATE chatbot_draw_context_0004 SET image_data=x'1234' WHERE rowid=(SELECT max(rowid) FROM chatbot_draw_context_0004)", [])
    }).await.expect("change image");
    let failure = draw_migration::restore(&legacy.db)
        .await
        .expect_err("changed payload");
    assert!(
        failure
            .to_string()
            .contains("preserved blob identity differs"),
        "{failure}"
    );
    legacy.db.read(|connection| {
        let counts: (i64, i64, i64) = connection.query_row(
            "SELECT (SELECT count(*) FROM chatbot_draw_context_0004), (SELECT count(*) FROM draw_image_scopes), (SELECT count(*) FROM draw_image_blobs)",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))
        )?;
        assert_eq!(counts,(2,0,0));
        Ok::<_,sqlitedb::Error>(())
    }).await.expect("no partial restore");
    legacy.db.close().await.expect("close");
}
