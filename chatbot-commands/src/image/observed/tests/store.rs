use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_features::media::ImageSource;
use chatbot_features::types::MessageContext;
use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use crate::image::observed::{ObservedError, StateStore, TTL, prune_expired, store_key};

const IMAGE_URL: &str = "https://example.com/image.png";
const ROOM: &str = "room-1";
const CHAT_LOG: &str = "image-chat-log-1";
const BASE_UNIX: u64 = 1_777_420_800;

fn base() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(BASE_UNIX)
}

fn stored(chat_log_id: &str) -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        chat_log_id: chat_log_id.to_owned(),
        ..MessageContext::default()
    }
}

fn lookup(anchor: &str) -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        observed_thread_id: anchor.to_owned(),
        ..MessageContext::default()
    }
}

fn url_source() -> Vec<ImageSource> {
    vec![ImageSource::url(IMAGE_URL).expect("url source")]
}

async fn harness() -> (TempState, StateStore) {
    let state = TempState::open().await;
    let store = StateStore::new(state.db.clone(), TTL);
    (state, store)
}

async fn found(store: &StateStore, anchor: &str, now: SystemTime) -> bool {
    store
        .get_sources_at(&lookup(anchor), now)
        .await
        .expect("get sources")
        .is_some()
}

#[tokio::test]
async fn thread_lookup_returns_the_root_image() {
    let (state, store) = harness().await;
    let meta = MessageContext {
        user_id: "image-author".to_owned(),
        ..stored(CHAT_LOG)
    };
    store
        .store_sources_at(&meta, &url_source(), base())
        .await
        .expect("store");
    let asking = MessageContext {
        user_id: "asking-user".to_owned(),
        ..lookup(CHAT_LOG)
    };
    let got = store.get_sources_at(&asking, base()).await.expect("get");
    assert_eq!(got, Some(url_source()));
    state.close().await;
}

#[tokio::test]
async fn expiry_hides_items_after_the_ttl_but_not_within_the_reply_window() {
    let (state, store) = harness().await;
    store
        .store_sources_at(&stored(CHAT_LOG), &url_source(), base())
        .await
        .expect("store");
    assert!(found(&store, CHAT_LOG, base() + Duration::from_mins(30)).await);
    assert!(found(&store, CHAT_LOG, base() + TTL - Duration::from_millis(1)).await);
    assert!(!found(&store, CHAT_LOG, base() + TTL + Duration::from_secs(1)).await);
    state.close().await;
}

#[tokio::test]
async fn missing_anchors_are_rejected() {
    let (state, store) = harness().await;
    let room_only = MessageContext {
        room_id: ROOM.to_owned(),
        ..MessageContext::default()
    };
    let written = store
        .store_sources_at(&room_only, &url_source(), base())
        .await;
    assert!(
        matches!(written, Err(ObservedError::AnchorKey)),
        "{written:?}"
    );
    let fetched = store.get_sources_at(&room_only, base()).await;
    assert!(
        matches!(fetched, Err(ObservedError::AnchorKey)),
        "{fetched:?}"
    );
    let invalid = store.store_sources_at(&stored(CHAT_LOG), &[], base()).await;
    assert!(
        matches!(invalid, Err(ObservedError::InvalidSource)),
        "{invalid:?}"
    );
    state.close().await;
}

#[tokio::test]
async fn capacity_evicts_the_oldest_anchor() {
    let (state, mut store) = harness().await;
    store.max_records = 2;
    for (offset, anchor) in (0..).zip(["oldest", "middle", "newest"]) {
        let now = base() + Duration::from_secs(offset);
        store
            .store_sources_at(&stored(anchor), &url_source(), now)
            .await
            .expect("store");
    }
    let now = base() + Duration::from_secs(2);
    assert!(!found(&store, "oldest", now).await);
    assert!(found(&store, "middle", now).await);
    assert!(found(&store, "newest", now).await);
    state.close().await;
}

#[tokio::test]
async fn capacity_breaks_timestamp_ties_by_key() {
    let (state, mut store) = harness().await;
    store.max_records = 2;
    let anchors = ["tie-b", "tie-c", "tie-a"];
    for anchor in anchors {
        store
            .store_sources_at(&stored(anchor), &url_source(), base())
            .await
            .expect("store");
    }
    let evicted = anchors
        .iter()
        .min_by_key(|anchor| store_key(&stored(anchor)).expect("key"))
        .copied()
        .expect("anchor");
    for anchor in anchors {
        assert_eq!(
            found(&store, anchor, base()).await,
            anchor != evicted,
            "{anchor}"
        );
    }
    state.close().await;
}

#[tokio::test]
async fn expired_items_do_not_count_toward_capacity() {
    let (state, mut store) = harness().await;
    store.max_records = 2;
    for (index, anchor) in (0_u32..).zip(["expired", "older", "newer"]) {
        let now = base() + TTL * index.min(1) + Duration::from_secs(u64::from(index));
        store
            .store_sources_at(&stored(anchor), &url_source(), now)
            .await
            .expect("store");
    }
    let now = base() + TTL + Duration::from_secs(2);
    assert!(found(&store, "older", now).await);
    assert!(found(&store, "newer", now).await);
    state.close().await;
}

#[tokio::test]
async fn corrupted_or_foreign_rows_are_rejected() {
    let (state, store) = harness().await;
    store
        .store_sources_at(&stored(CHAT_LOG), &url_source(), base())
        .await
        .expect("store");
    store
        .store_sources_at(&stored("other"), &url_source(), base())
        .await
        .expect("store");
    let swap = "UPDATE observed_image_context SET payload = (SELECT payload FROM observed_image_context WHERE scope_key = ?1) WHERE scope_key = ?2";
    let other_key = store_key(&stored("other")).expect("key").into_bytes();
    let own_key = store_key(&stored(CHAT_LOG)).expect("key").into_bytes();
    state
        .exec(swap, vec![Value::Blob(other_key), Value::Blob(own_key)])
        .await
        .expect("swap payload");
    let foreign = store.get_sources_at(&lookup(CHAT_LOG), base()).await;
    assert!(
        matches!(foreign, Err(ObservedError::InvalidSource)),
        "{foreign:?}"
    );
    state
        .exec(
            "UPDATE observed_image_context SET payload = X'7B7D'",
            Vec::new(),
        )
        .await
        .expect("blank payload");
    let blank = store.get_sources_at(&lookup("other"), base()).await;
    assert!(
        matches!(blank, Err(ObservedError::InvalidSource)),
        "{blank:?}"
    );
    state.close().await;
}

#[tokio::test]
async fn future_records_beyond_the_clock_skew_are_rejected() {
    let (state, store) = harness().await;
    let future = base() + Duration::from_mins(3);
    store
        .store_sources_at(&stored(CHAT_LOG), &url_source(), future)
        .await
        .expect("store");
    let early = store.get_sources_at(&lookup(CHAT_LOG), base()).await;
    assert!(
        matches!(early, Err(ObservedError::InvalidSource)),
        "{early:?}"
    );
    assert!(found(&store, CHAT_LOG, base() + Duration::from_mins(1)).await);
    state.close().await;
}

#[tokio::test]
async fn prune_removes_expired_rows_in_bounded_batches() {
    let (state, store) = harness().await;
    for anchor in ["first", "second"] {
        store
            .store_sources_at(&stored(anchor), &url_source(), base())
            .await
            .expect("store");
    }
    store
        .store_sources_at(&stored("live"), &url_source(), SystemTime::now())
        .await
        .expect("store live");
    let prune = |limit| {
        state
            .db
            .write(WriteOptions::default(), move |tx| prune_expired(tx, limit))
    };
    assert_eq!(prune(1).await.expect("first batch"), 1);
    assert_eq!(prune(10).await.expect("second batch"), 1);
    assert_eq!(prune(10).await.expect("nothing left"), 0);
    assert!(found(&store, "live", SystemTime::now()).await);
    state.close().await;
}
