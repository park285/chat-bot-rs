use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use base64ct::{Base64, Encoding};
use chatbot_platform::digest::sha256;
use sqlitedb::rusqlite::params;
use sqlitedb::{Db, DbPath, WriteOptions};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{StateDb, draw_migration, migrations, open, options, unix_ms};

const SEED_DRAW_CONTEXT: &str = include_str!("fixture/seed_draw_context.sql");

pub struct LegacyDraws {
    directory: tempfile::TempDir,
    path: PathBuf,
    pub db: StateDb,
    pub stored: i64,
    pub expires: i64,
}

impl LegacyDraws {
    pub async fn open(invalid: bool) -> Self {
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
        let keys = [
            b"bot:draw:state:{room:user}:thread:anchor:user",
            b"bot:draw:state:{room:user}:anchor:anchor:user",
        ];
        let payload = serde_json::to_vec(&serde_json::json!({"prompt":"old image", "image":{"data": if invalid { "?".to_owned() } else { Base64::encode_string(b"old image bytes") }, "mimeType":"image/png"}, "editCount":2, "meta":{"roomId":"room","userId":"user","observedThreadId":"anchor","roomType":"O"}, "storedAt":stamp})).expect("payload");
        db.write(WriteOptions::default(), move |tx| {
            for key in keys {
                tx.execute(
                    SEED_DRAW_CONTEXT,
                    params![sha256(key), sha256(b"user"), payload, stored, expires],
                )?;
            }
            tx.execute(
                SEED_DRAW_CONTEXT,
                params![[9_u8; 32], sha256(b"user"), vec![0_u8], stored, stored - 1],
            )?;
            Ok::<_, sqlitedb::Error>(())
        })
        .await
        .expect("seed");
        Self {
            directory,
            path,
            db,
            stored,
            expires,
        }
    }

    pub async fn preserve(mut self) -> Self {
        self.db = self
            .db
            .upgrade(&migrations(), draw_migration::prepare, async |_| Ok(()))
            .await
            .expect("preserve and migrate");
        self
    }

    pub async fn reopen(&self) -> StateDb {
        assert!(self.directory.path().exists());
        open(self.path.clone()).await.expect("upgrade")
    }
}
