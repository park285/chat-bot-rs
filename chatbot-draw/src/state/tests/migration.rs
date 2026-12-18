use std::sync::Arc;

use chatbot_platform::digest::sha256;
use chatbot_state::storage::statedb::fixture::LegacyDraws;
use sqlitedb::rusqlite::params;

use crate::StateStore;
use chatbot_features::types::MessageContext;

async fn verify(legacy: &LegacyDraws) {
    let db = legacy.reopen().await;
    let (stored, expires) = (legacy.stored, legacy.expires);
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
        .get(&MessageContext {
            room_id: "room".into(),
            user_id: "user".into(),
            observed_thread_id: "anchor".into(),
            room_type: "O".into(),
            ..MessageContext::default()
        })
        .await
        .expect("read image")
        .expect("preserved");
    assert_eq!(image.image.data.as_ref(), b"old image bytes");
    assert_eq!(image.edit_count, 2);
    assert_eq!(image.prompt, "old image");
    db.close().await.expect("close");
}

#[tokio::test]
async fn unexpired_legacy_images_keep_both_scopes_and_survive_reopening() {
    let legacy = LegacyDraws::open(false).await;
    legacy.db.close().await.expect("close old");
    verify(&legacy).await;
    verify(&legacy).await;
}

#[tokio::test]
async fn startup_resumes_the_preserved_images_after_migration_committed_before_restore() {
    let legacy = LegacyDraws::open(false).await.preserve().await;
    legacy.db.close().await.expect("interrupt before restore");
    verify(&legacy).await;
}
