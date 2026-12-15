use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use super::{PNG, image_state, open_chat_meta, probe_time};
use crate::bot::draw::state::scope_keys;
use crate::bot::draw::state::{StateError, StateStore, prune_expired};
use crate::bot::media::MAX_IMAGE_BYTES;
use crate::bot::types::MessageContext;
use crate::platform::digest::sha256_hex;
use crate::tests::support::TempState;

const BLOB_ROWS: &str = "SELECT count(*) FROM draw_image_blobs";
const SCOPE_ROWS: &str = "SELECT count(*) FROM draw_image_scopes";

fn later() -> SystemTime {
    probe_time() + Duration::from_mins(5)
}

fn next_day() -> SystemTime {
    probe_time() + Duration::from_hours(25)
}

async fn count_rows(state: &TempState, sql: &'static str) -> i64 {
    state
        .db
        .read(move |connection| {
            connection
                .query_row(sql, [], |row| row.get(0))
                .map_err(|source| StateError::Sql("count", source))
        })
        .await
        .expect("count rows")
}

async fn blob_rows(state: &TempState) -> i64 {
    count_rows(state, BLOB_ROWS).await
}

async fn scope_rows(state: &TempState) -> i64 {
    count_rows(state, SCOPE_ROWS).await
}

fn thread(meta: &MessageContext, thread_id: &str) -> MessageContext {
    MessageContext {
        thread_id: thread_id.to_owned(),
        observed_thread_id: thread_id.to_owned(),
        ..meta.clone()
    }
}

#[tokio::test]
async fn stored_state_is_found_through_every_alias_until_it_expires() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let meta = open_chat_meta();
    store
        .store(image_state("prompt", PNG.to_vec()), &meta)
        .await
        .expect("store");
    assert_eq!(blob_rows(&state).await, 1);
    assert_eq!(scope_rows(&state).await, 2);
    let found = store.get(&meta).await.expect("get").expect("state");
    assert_eq!((found.prompt.as_str(), found.edit_count), ("prompt", 1));
    assert_eq!(found.stored_at, probe_time());
    assert_eq!(found.image.data, &PNG[..]);
    assert_eq!(found.image.mime_type, "image/png");
    let anchor = MessageContext {
        observed_thread_id: String::new(),
        thread_id: String::new(),
        chat_log_id: "thr ead".to_owned(),
        ..meta.clone()
    };
    assert!(store.get(&anchor).await.expect("anchor").is_some());
    let expired = StateStore::new(state.db.clone()).with_clock(next_day);
    assert_eq!(expired.get(&meta).await.expect("expired"), None);
    let pruned = state
        .db
        .write(WriteOptions::default(), |tx| prune_expired(tx, 10))
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    assert_eq!(blob_rows(&state).await, 0);
    assert_eq!(scope_rows(&state).await, 0);
    state.close().await;
}

#[tokio::test]
async fn overwriting_a_scope_prunes_the_replaced_orphan_blob() {
    let state = TempState::open().await;
    let meta = open_chat_meta();
    let initial = StateStore::new(state.db.clone()).with_clock(probe_time);
    initial
        .store(image_state("first", PNG.to_vec()), &meta)
        .await
        .expect("first");
    let updated = StateStore::new(state.db.clone()).with_clock(later);
    updated
        .store(image_state("second", PNG.to_vec()), &meta)
        .await
        .expect("second");
    assert_eq!(blob_rows(&state).await, 1);
    assert_eq!(scope_rows(&state).await, 2);
    let found = updated.get(&meta).await.expect("get").expect("state");
    assert_eq!(found.prompt, "second");
    state.close().await;
}

#[tokio::test]
async fn an_older_write_never_replaces_a_newer_state() {
    let state = TempState::open().await;
    let meta = open_chat_meta();
    let newer = StateStore::new(state.db.clone()).with_clock(later);
    newer
        .store(image_state("newer", PNG.to_vec()), &meta)
        .await
        .expect("newer");
    let older = StateStore::new(state.db.clone()).with_clock(probe_time);
    older
        .store(image_state("older", PNG.to_vec()), &meta)
        .await
        .expect("older");
    let found = newer.get(&meta).await.expect("get").expect("state");
    assert_eq!(found.prompt, "newer");
    state.close().await;
}

#[tokio::test]
async fn per_user_capacity_counts_unique_blobs_across_aliases() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let meta = open_chat_meta();
    for index in 0..8 {
        let scoped = thread(&meta, &format!("thread-{index}"));
        store
            .store(image_state("p", PNG.to_vec()), &scoped)
            .await
            .expect("within capacity");
    }
    assert_eq!(blob_rows(&state).await, 8);
    assert_eq!(scope_rows(&state).await, 16);
    let error = store
        .store(image_state("p", PNG.to_vec()), &thread(&meta, "thread-8"))
        .await
        .expect_err("over capacity");
    assert!(
        matches!(
            error,
            StateError::Limit {
                kind: "user record count",
                actual: 9,
                limit: 8
            }
        ),
        "{error}"
    );
    assert_eq!(blob_rows(&state).await, 8);
    state.close().await;
}

#[tokio::test]
async fn global_capacity_counts_other_users() {
    let state = TempState::open().await;
    state
        .exec(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) INSERT INTO draw_image_blobs (blob_id, owner_id, image_data, mime_type, metadata_json, stored_at, expires_at, valid_until) SELECT randomblob(32), zeroblob(32), x'00', 'image/png', x'7b7d', 1, ?1, ?1 FROM n",
            vec![Value::Integer(i64::MAX)],
        )
        .await
        .expect("seed rows");
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let error = store
        .store(image_state("p", PNG.to_vec()), &open_chat_meta())
        .await
        .expect_err("over global capacity");
    assert!(
        matches!(
            error,
            StateError::Limit {
                kind: "global record count",
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(blob_rows(&state).await, 2000);
    state.close().await;
}

#[tokio::test]
async fn oversized_images_never_reach_the_database() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let error = store
        .store(
            image_state("p", vec![0; MAX_IMAGE_BYTES + 1]),
            &open_chat_meta(),
        )
        .await
        .expect_err("oversized");
    assert!(
        matches!(
            error,
            StateError::Limit {
                kind: "image bytes",
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(blob_rows(&state).await, 0);
    state.close().await;
}

#[tokio::test]
async fn invalid_rows_are_skipped_or_reported() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let meta = open_chat_meta();
    store
        .store(image_state("p", PNG.to_vec()), &meta)
        .await
        .expect("store");
    state
        .exec(
            "INSERT INTO draw_image_blobs (blob_id, owner_id, image_data, mime_type, metadata_json, stored_at, expires_at, valid_until) SELECT zeroblob(32), owner_id, image_data, mime_type, x'7b7d', stored_at, expires_at, valid_until FROM draw_image_blobs LIMIT 1",
            Vec::new(),
        )
        .await
        .expect("seed corrupt blob");
    state
        .exec(
            "UPDATE draw_image_scopes SET blob_id = zeroblob(32) WHERE rowid = (SELECT min(rowid) FROM draw_image_scopes)",
            Vec::new(),
        )
        .await
        .expect("point one alias to corrupt blob");
    assert!(store.get(&meta).await.expect("valid alias").is_some());
    state
        .exec(
            "UPDATE draw_image_blobs SET metadata_json = x'7b7d'",
            Vec::new(),
        )
        .await
        .expect("corrupt every blob");
    let error = store.get(&meta).await.expect_err("no valid candidate");
    assert!(matches!(error, StateError::NoValidCandidate(2)), "{error}");
    state.close().await;
}

#[tokio::test]
async fn records_of_another_scope_are_rejected() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let meta = open_chat_meta();
    let other = MessageContext {
        user_id: "someone-else".to_owned(),
        ..meta.clone()
    };
    store
        .store(image_state("p", PNG.to_vec()), &other)
        .await
        .expect("store other");
    let scope = sha256_hex(scope_keys(&meta).expect("keys")[0].as_bytes());
    state
        .exec(
            "INSERT INTO draw_image_scopes SELECT unhex(?1), blob_id, owner_id, stored_at, expires_at, valid_until FROM draw_image_scopes LIMIT 1",
            vec![Value::Text(scope)],
        )
        .await
        .expect("alias another user's record");
    let error = store.get(&meta).await.expect_err("foreign record");
    assert!(matches!(error, StateError::NoValidCandidate(1)), "{error}");
    state.close().await;
}

#[tokio::test]
async fn a_newer_anchor_returns_its_own_bytes_when_a_thread_matches_an_older_blob() {
    let state = TempState::open().await;
    let context = open_chat_meta();
    let old = StateStore::new(state.db.clone()).with_clock(probe_time);
    old.store(image_state("first", vec![1; 45]), &context)
        .await
        .expect("thread and anchor");
    let anchor = MessageContext {
        observed_thread_id: String::new(),
        thread_id: String::new(),
        chat_log_id: context.observed_thread_id.clone(),
        ..context.clone()
    };
    let new = StateStore::new(state.db.clone()).with_clock(later);
    new.store(image_state("second", vec![2; 12]), &anchor)
        .await
        .expect("anchor only");
    assert_eq!(blob_rows(&state).await, 2);
    let found = new.get(&context).await.expect("read").expect("image");
    assert_eq!(found.prompt, "second");
    assert_eq!(found.image.data.as_ref(), &[2; 12]);
    let thread = MessageContext {
        room_type: String::new(),
        ..context
    };
    let original = new
        .get(&thread)
        .await
        .expect("read thread")
        .expect("original");
    assert_eq!(original.prompt, "first");
    assert_eq!(original.image.data.as_ref(), &[1; 45]);
    state.close().await;
}

#[tokio::test]
async fn a_reader_finishes_its_original_image_while_a_writer_replaces_both_scopes() {
    use crate::bot::draw::state::store::{Candidates, scope_ids};

    let state = TempState::open().await;
    let meta = open_chat_meta();
    let first = StateStore::new(state.db.clone()).with_clock(probe_time);
    first
        .store(image_state("first", vec![8; 321]), &meta)
        .await
        .expect("first");
    let keys = scope_keys(&meta).expect("keys");
    let db = state.db.clone();
    let (selected, ready) = tokio::sync::oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let reading = tokio::spawn(async move {
        db.read(move |connection| {
            let snapshot = connection.unchecked_transaction().expect("read");
            let candidates = Candidates::read(&snapshot, &scope_ids(&keys), &keys, later())?;
            selected.send(()).expect("selection");
            wait.recv_timeout(Duration::from_secs(20))
                .expect("replacement");
            candidates.finish(&snapshot)
        })
        .await
    });
    ready.await.expect("reader selected");
    let second = StateStore::new(state.db.clone()).with_clock(later);
    second
        .store(image_state("second", vec![9; 456]), &meta)
        .await
        .expect("second");
    assert_eq!(blob_rows(&state).await, 1);
    resume.send(()).expect("resume reader");
    let old = reading
        .await
        .expect("reader")
        .expect("read")
        .expect("original");
    assert_eq!(old.prompt, "first");
    assert_eq!(old.image.data.as_ref(), &[8; 321]);
    let current = second.get(&meta).await.expect("read").expect("current");
    assert_eq!(current.prompt, "second");
    assert_eq!(current.image.data.as_ref(), &[9; 456]);
    state.close().await;
}
