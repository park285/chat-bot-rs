use std::time::{Duration, UNIX_EPOCH};

use chatbot_features::media::{ImageSource, MediaRef, MediaRefParts};
use chatbot_features::types::MessageContext;
use chatbot_state::testsupport::TempState;
use iris_client::webhook::MESSAGE_TYPE_PHOTO;
use sqlitedb::rusqlite::OptionalExtension;
use time::OffsetDateTime;

use crate::image::observed::{
    MessageSnapshot, ObservedError, Record, StateStore, TTL, escape_key_part, lookup_key, store_key,
};

type StoredRow = (String, Vec<u8>, i64, String, i64, i64, i64, i64);

const STORED_MS: u64 = 1_786_579_200_000;

fn capability() -> MediaRef {
    MediaRef::new(MediaRefParts {
        version: 1,
        message_id: "outer-message".to_owned(),
        source_generation_id: 0,
        raw_source_log_id: 11,
        source_log_id: 12,
        chat_id: "13".to_owned(),
        chat_log_id: "14".to_owned(),
        kind: MESSAGE_TYPE_PHOTO.to_owned(),
        media_index: 0,
        media_count: 1,
    })
    .expect("media ref")
}

#[test]
fn snapshots_preserve_the_thread_reply_preference() {
    let meta = MessageContext {
        thread_id: "image-chat-log-1".to_owned(),
        canonical_message_id: "message:image-1".to_owned(),
        thread_replies: Some(false),
        ..MessageContext::default()
    };
    let restored = MessageSnapshot::from_context(&meta).to_context();
    assert_eq!(restored.thread_replies, Some(false));
    assert_eq!(restored.thread_id, "image-chat-log-1");
    assert_eq!(restored.canonical_message_id, "message:image-1");
    let legacy = MessageSnapshot::default().to_context();
    assert!(legacy.thread_from_chat_log_graft);
}

#[test]
fn keys_use_the_v2_namespace_and_query_escaping() {
    let meta = MessageContext {
        room_id: "room-1".to_owned(),
        chat_log_id: "image-chat-log-1".to_owned(),
        ..MessageContext::default()
    };
    assert_eq!(
        store_key(&meta).as_deref(),
        Ok("bot:observed:image:v2:{records}:room-1:anchor:image-chat-log-1")
    );
    let spaced = MessageContext {
        room_id: " room 1 ".to_owned(),
        observed_thread_id: "  ".to_owned(),
        thread_id: " 가/b+c~d ".to_owned(),
        ..MessageContext::default()
    };
    assert_eq!(
        lookup_key(&spaced).as_deref(),
        Ok("bot:observed:image:v2:{records}:room+1:anchor:%EA%B0%80%2Fb%2Bc~d")
    );
    assert_eq!(escape_key_part(" \t"), "");
    assert_eq!(escape_key_part("a&b=c%"), "a%26b%3Dc%25");
}

#[test]
fn records_encode_in_stored_field_order_with_kst_timestamps() {
    let meta = MessageContext {
        room_id: "room-1".to_owned(),
        chat_log_id: "log-1".to_owned(),
        thread_scope: 2,
        thread_replies: Some(true),
        ..MessageContext::default()
    };
    let stamp =
        OffsetDateTime::from_unix_timestamp_nanos(1_777_420_800_120_000_000).expect("stamp");
    let sources = [ImageSource::url("https://example.com/a.png").expect("url")];
    let record = Record::new(&sources, &meta, stamp).expect("record");
    let encoded = record.encode().expect("encode");
    assert_eq!(
        encoded,
        r#"{"sources":[{"url":"https://example.com/a.png"}],"meta":{"roomId":"room-1","threadId":"","threadScope":2,"observedThreadId":"","chatLogId":"log-1","roomType":"","roomLinkId":"","userId":"","canonicalMessageId":"","threadFromChatLogGraft":false,"threadIdentityKnown":true,"threadRepliesEnabled":true,"threadRepliesKnown":true},"storedAt":"2026-04-29T09:00:00.12+09:00"}"#
    );
    assert_eq!(Record::decode(&encoded), Some(record));
}

#[test]
fn records_whose_kst_date_passes_year_9999_fail_to_encode() {
    let meta = MessageContext {
        room_id: "room-1".to_owned(),
        chat_log_id: "log-1".to_owned(),
        ..MessageContext::default()
    };
    let sources = [ImageSource::url("https://example.com/a.png").expect("url")];
    let kst_year_10000 = OffsetDateTime::from_unix_timestamp(253_402_268_400).expect("stamp");
    let record = Record::new(&sources, &meta, kst_year_10000).expect("record");
    assert!(matches!(record.encode(), Err(ObservedError::Encode)));
}

#[test]
fn scope_checks_accept_clocks_at_the_end_of_the_supported_range() {
    let meta = MessageContext {
        room_id: "room-1".to_owned(),
        chat_log_id: "log-1".to_owned(),
        ..MessageContext::default()
    };
    let sources = [ImageSource::url("https://example.com/a.png").expect("url")];
    let last_instant = OffsetDateTime::from_unix_timestamp(253_402_300_799).expect("stamp");
    let record = Record::new(&sources, &meta, last_instant).expect("record");
    let key = store_key(&meta).expect("key");
    assert_eq!(record.validate_scope(&key, last_instant), Ok(last_instant));
}

#[test]
fn stored_record_decoding_follows_strict_json_rules() {
    let valid = r#"{"sources":[{"url":"https://example.com/a.png"}],"meta":{"roomId":"r","chatLogId":"l"},"storedAt":"2026-04-29T00:00:00Z","extra":1}"#;
    let record = Record::decode(valid).expect("unknown members are allowed");
    assert_eq!(record.meta.room_id, "r");
    assert_eq!(Record::decode("null"), Some(Record::default()));
    for invalid in [
        r#"{"sources":[],"sources":[]}"#,
        r#"{"meta":{"roomId":1}}"#,
        r#"{"meta":{"threadScope":1.5}}"#,
        r#"{"storedAt":"yesterday"}"#,
        r#"{"sources":[{"url":"https://example.com/a.png","extra":1}]}"#,
        r#"{"sources":[{"url":"x","mediaRef":null}]}"#,
        r#"{"x":"\ud800"}"#,
    ] {
        assert_eq!(Record::decode(invalid), None, "{invalid}");
    }
}

#[test]
fn stored_timestamps_follow_strict_rfc3339_rules() {
    let stamp = |text: &str| {
        Record::decode(&format!(r#"{{"storedAt":"{text}"}}"#))
            .and_then(|record| record.stored_at)
            .map(|at| (at.unix_timestamp(), at.nanosecond()))
    };
    assert_eq!(stamp("2026-04-29T09:00:00+09:00"), Some((1_777_420_800, 0)));
    assert_eq!(
        stamp("2026-04-29T00:00:00.1234567891Z"),
        Some((1_777_420_800, 123_456_789))
    );
    assert_eq!(stamp("2026-04-29T00:00:00-00:00"), Some((1_777_420_800, 0)));
    assert_eq!(stamp("2026-04-29T00:00:00+23:59"), Some((1_777_334_460, 0)));
    for rejected in [
        "2026-04-29t00:00:00Z",
        "2026-04-29T00:00:00z",
        "2026-04-29 00:00:00Z",
        "2026-04-29T00:00:00,5Z",
        "2026-04-29T00:00:00.Z",
        "2026-04-29T23:59:60Z",
        "2026-04-29T24:00:00Z",
        "2026-02-30T00:00:00Z",
        "2026-04-29T00:00:00+24:00",
        "2026-04-29T00:00:00+09:60",
        "2026-04-29T00:00:00+0900",
        "2026-04-29T00:00:00+9999999999:00",
        "2026-04-29T00:00:00",
        "+2026-04-29T00:00:00Z",
    ] {
        assert_eq!(stamp(rejected), None, "{rejected}");
    }
}

#[tokio::test]
async fn capability_sources_round_trip_through_stored_rows() {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone(), Duration::ZERO);
    let now = UNIX_EPOCH + Duration::from_millis(STORED_MS);
    let meta = MessageContext {
        room_id: "room-1".to_owned(),
        chat_log_id: "image-chat-log-1".to_owned(),
        ..MessageContext::default()
    };
    let sources = [ImageSource::Capability(capability())];
    store
        .store_sources_at(&meta, &sources, now)
        .await
        .expect("store");
    let lookup = MessageContext {
        room_id: "room-1".to_owned(),
        observed_thread_id: "image-chat-log-1".to_owned(),
        ..MessageContext::default()
    };
    let got = store.get_sources_at(&lookup, now).await.expect("get");
    assert_eq!(got.as_deref(), Some(&sources[..]));
    let (key, scope_id, scope_len, payload, indexed, stored_ms, expires, valid_until) =
        stored_row(&state).await;
    assert_eq!(
        key,
        "bot:observed:image:v2:{records}:room-1:anchor:image-chat-log-1"
    );
    assert_eq!(
        scope_id,
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, key.as_bytes()).as_ref()
    );
    assert_eq!(scope_len, 32);
    assert!(
        payload.ends_with(r#""storedAt":"2026-08-13T09:00:00+09:00"}"#),
        "{payload}"
    );
    let ttl_ms = i64::try_from(TTL.as_millis()).expect("ttl");
    assert_eq!((indexed, stored_ms), (1_786_579_200_000, 1_786_579_200_000));
    assert_eq!(
        (expires, valid_until),
        (1_786_579_200_000 + ttl_ms, 1_786_579_200_000 + ttl_ms)
    );
    state.close().await;
}

async fn stored_row(state: &TempState) -> StoredRow {
    let row: Option<StoredRow> = state
        .db
        .read(|connection| {
            connection
                .query_row(
                    "SELECT CAST(scope_key AS TEXT), scope_id, length(scope_id), CAST(payload AS TEXT), indexed_at_ms, stored_at, expires_at, valid_until FROM observed_image_context WHERE typeof(scope_key) = 'blob' AND typeof(payload) = 'blob'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?)),
                )
                .optional()
                .map_err(sqlitedb::Error::from)
        })
        .await
        .expect("read row");
    row.expect("blob row")
}
