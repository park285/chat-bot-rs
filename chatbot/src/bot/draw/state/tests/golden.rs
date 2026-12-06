use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{PNG, image_state, open_chat_meta, probe_time};
use crate::bot::draw::state::keys::{query_escape, scope_keys};
use crate::bot::draw::state::record::{decode, encode_metadata};
use crate::bot::draw::state::store::scope_ids;
use crate::bot::draw::state::{StateError, StateStore};
use crate::bot::types::MessageContext;
use crate::platform::digest::{hex, sha256};
use crate::tests::support::TempState;

const STATE: &str = include_str!("../../testdata/state.json");

#[derive(Deserialize)]
struct Golden {
    previous: Previous,
}

#[derive(Deserialize)]
struct Previous {
    escapes: BTreeMap<String, String>,
    keys: BTreeMap<String, Vec<String>>,
    scopes: BTreeMap<String, String>,
    owner: String,
    rows: Vec<Value>,
}

fn golden() -> Golden {
    serde_json::from_str(STATE).expect("state golden")
}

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

fn probe_metas() -> BTreeMap<&'static str, MessageContext> {
    BTreeMap::from([
        ("observed_open", open_chat_meta()),
        ("observed_plain", meta("", "", ("obs", "other"), "")),
        ("thread_only", meta("", "", ("", " t1 "), "")),
        ("anchor_open", meta("", "link", ("", ""), "77")),
        ("anchor_closed", meta("", "", ("", ""), "77")),
        ("root", meta("", "", ("", ""), "")),
    ])
}

#[test]
fn key_escaping_matches_the_previous_implementation() {
    for (input, want) in golden().previous.escapes {
        let got = if input.chars().count() == 1 {
            query_escape(&input)
        } else {
            query_escape(input.trim())
        };
        assert_eq!(got, want, "{input:?}");
    }
}

#[test]
fn scope_keys_and_ids_match_the_previous_implementation() {
    let previous = golden().previous;
    for (name, meta) in probe_metas() {
        let keys = scope_keys(&meta).expect(name);
        assert_eq!(keys, previous.keys[name], "{name}");
        assert_eq!(scope_ids(&keys), previous.scopes[name], "{name}");
    }
    assert_eq!(hex(&sha256(b"user/1+2")), previous.owner);
}

#[test]
fn records_are_read_and_written_without_base64_image_duplication() {
    let state = image_state("  고양이 그림\nEdit request: 모자 추가  ", PNG.to_vec());
    let raw = encode_metadata(
        &state.prompt,
        state.edit_count,
        &open_chat_meta(),
        probe_time(),
    )
    .expect("encode metadata");
    let json = String::from_utf8(raw.clone()).expect("utf-8");
    assert!(!json.contains("iVBORw0KGgo"), "{json}");
    assert!(
        json.contains("\"storedAt\":\"2026-07-18T23:09:00.123456789Z\""),
        "{json}"
    );
    let later = probe_time() + std::time::Duration::from_mins(1);
    let decoded = decode(PNG.to_vec(), "image/png", &raw, later).expect("decode");
    assert_eq!(decoded.state.stored_at, probe_time());
    assert_eq!(decoded.state.image.data, &PNG[..]);
    assert_eq!(decoded.state.image.mime_type, "image/png");
    assert_eq!(decoded.meta, open_chat_meta());
}

const SCOPE_ROWS: &str = "SELECT hex(scope_id), typeof(scope_id), hex(owner_id), typeof(owner_id), typeof(blob_id), stored_at, expires_at, valid_until FROM draw_image_scopes ORDER BY hex(scope_id)";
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
                    Ok(json!([
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                    ]))
                })
                .map_err(StateError::sql("rows"))?;
            rows.collect::<Result<Vec<Value>, _>>()
                .map_err(StateError::sql("rows"))
        })
        .await
        .expect("rows");
    assert_eq!(rows, golden().previous.rows);
    state.close().await;
}
