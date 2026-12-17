use sqlitedb::WriteOptions;

use super::super::draw_migration;
use super::super::fixture::LegacyDraws;

#[tokio::test]
async fn malformed_live_legacy_payload_keeps_original_rows_and_migration_ledger() {
    let legacy = LegacyDraws::open(true).await;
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
async fn changed_preserved_bytes_do_not_partially_restore_images_or_drop_staging() {
    let legacy = LegacyDraws::open(false).await.preserve().await;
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
