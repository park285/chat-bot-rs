use super::{PNG, image_state, open_chat_meta, probe_time};
use crate::bot::draw::state::scope_keys;
use crate::bot::draw::state::store::scope_ids;
use crate::bot::draw::state::{StateError, StateStore};
use crate::bot::types::MessageContext;
use crate::platform::digest::{hex, sha256};
use crate::storage::draw_context::record::{RecordMeta, decode, encode_metadata};
use crate::tests::support::TempState;

fn meta(
    room_type: &str,
    room_link_id: &str,
    thread: (&str, &str),
    chat_log_id: &str,
) -> MessageContext {
    MessageContext {
        room_id: "room".to_owned(),
        user_id: "user".to_owned(),
        observed_thread_id: thread.0.to_owned(),
        thread_id: thread.1.to_owned(),
        chat_log_id: chat_log_id.to_owned(),
        room_type: room_type.to_owned(),
        room_link_id: MessageContext::trimmed_non_empty(room_link_id),
        ..MessageContext::default()
    }
}

#[test]
fn scope_keys_distinguish_contexts() {
    let observed_open = scope_keys(&open_chat_meta()).expect("observed_open");
    let observed_plain = scope_keys(&meta("", "", ("obs", "other"), "")).expect("observed_plain");
    let thread_only = scope_keys(&meta("", "", ("", " t1 "), "")).expect("thread_only");
    let anchor_open = scope_keys(&meta("", "link", ("", ""), "77")).expect("anchor_open");
    let anchor_closed = scope_keys(&meta("", "", ("", ""), "77")).expect("anchor_closed");
    let root = scope_keys(&meta("", "", ("", ""), "")).expect("root");

    assert_ne!(observed_open.len(), 0);
    assert_ne!(observed_open, observed_plain);
    assert_ne!(anchor_open, anchor_closed);
    assert_ne!(thread_only, root);
}

#[test]
fn scope_ids_are_deterministic_and_sha256_is_64_hex() {
    let samples = [
        open_chat_meta(),
        meta("", "", ("obs", "other"), ""),
        meta("", "", ("", " t1 "), ""),
        meta("", "link", ("", ""), "77"),
        meta("", "", ("", ""), "77"),
        meta("", "", ("", ""), ""),
    ];
    for context in &samples {
        let keys = scope_keys(context).expect("keys");
        let durable = RecordMeta::from(context);
        assert_eq!(scope_keys(&durable).expect("record keys"), keys);
        let ids = scope_ids(&keys);
        assert_ne!(ids, "");
        assert_eq!(ids, scope_ids(&keys));
    }
    assert_eq!(hex(&sha256(b"user/1+2")).len(), 64);
}

#[test]
fn records_are_read_and_written_without_base64_image_duplication() {
    let state = image_state("  고양이 그림\nEdit request: 모자 추가  ", PNG.to_vec());
    let raw = encode_metadata(
        &state.prompt,
        state.edit_count,
        RecordMeta::from(&open_chat_meta()),
        probe_time(),
    )
    .expect("encode metadata");
    let json = String::from_utf8(raw.clone()).expect("utf-8");
    assert_eq!(
        json,
        concat!(
            r#"{"prompt":"고양이 그림\nEdit request: 모자 추가","editCount":1,"meta":{"roomId":"18 47*~ä","#,
            r#""threadId":"thr ead","threadScope":2,"observedThreadId":"thr ead","chatLogId":"9001","#,
            r#""roomType":"OM","roomLinkId":"","userId":"user/1+2"},"storedAt":"2026-07-18T23:09:00.123456789Z"}"#
        )
    );
    assert!(
        json.contains("\"storedAt\":\"2026-07-18T23:09:00.123456789Z\""),
        "{json}"
    );
    let later = probe_time() + std::time::Duration::from_mins(1);
    let decoded = decode(PNG.len(), "image/png", &raw, later).expect("decode");
    assert_eq!(decoded.stored_at, probe_time());
    assert_eq!(decoded.prompt, state.prompt.trim());
    assert_eq!(decoded.edit_count, state.edit_count);
    assert_eq!(decoded.meta, RecordMeta::from(&open_chat_meta()));
    assert_eq!(
        scope_keys(&decoded.meta).expect("stored"),
        scope_keys(&open_chat_meta()).expect("incoming")
    );
}

const SCOPE_ROWS: &str = "SELECT typeof(scope_id), length(scope_id), typeof(owner_id), length(owner_id), typeof(blob_id), stored_at, expires_at, valid_until FROM draw_image_scopes ORDER BY hex(scope_id)";
const BLOB_ROW: &str = "SELECT count(*), length(image_data), mime_type FROM draw_image_blobs";

async fn read_blob_summary(state: &TempState) -> (i64, i64, String) {
    state
        .db
        .read(|connection| {
            connection
                .query_row(BLOB_ROW, [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(StateError::sql("blob"))
        })
        .await
        .expect("blob")
}

#[tokio::test]
async fn stored_rows_match_the_shared_layout() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone()).with_clock(probe_time);
    let image = image_state("고양이", PNG.to_vec());
    store.store(image, &open_chat_meta()).await.expect("store");
    assert_eq!(
        read_blob_summary(&state).await,
        (
            1,
            i64::try_from(PNG.len()).expect("len"),
            "image/png".to_owned()
        )
    );
    let rows = state
        .db
        .read(|connection| {
            let mut statement = connection
                .prepare(SCOPE_ROWS)
                .map_err(StateError::sql("rows"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                    ))
                })
                .map_err(StateError::sql("rows"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(StateError::sql("rows"))
        })
        .await
        .expect("rows");
    assert_eq!(
        rows.len(),
        scope_keys(&open_chat_meta()).expect("keys").len()
    );
    for (scope_ty, scope_len, owner_ty, owner_len, blob_ty, stored, expires, valid) in rows {
        assert_eq!((scope_ty.as_str(), scope_len), ("blob", 32));
        assert_eq!((owner_ty.as_str(), owner_len), ("blob", 32));
        assert_eq!(blob_ty, "blob");
        assert!(expires > stored);
        assert!(valid >= stored);
    }
    state.close().await;
}
