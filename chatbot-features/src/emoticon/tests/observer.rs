use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use chatbot_state::testsupport::TempState;

use crate::emoticon::fixture::{Recorder, sample_pack, sync_fixture_pack};
use crate::emoticon::{Observer, Settings, Store};

#[tokio::test]
async fn store_warm_and_select_record_cache_hits_misses_and_state() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let recorder = Arc::new(Recorder::default());
    let observer: Arc<dyn Observer> = recorder.clone();
    let store = Store::new(Arc::clone(&state.db), Settings::default(), Some(observer));

    let deadline = Instant::now() + Duration::from_secs(30);
    let warmed = store
        .warm("packcon", &AtomicBool::new(false), deadline)
        .await
        .expect("warm pack");
    assert!(warmed > 0);
    let selection = store.prepare("packcon", "죽어").await.expect("prepare");
    let image = store.select(&selection, "r0").await.expect("select");
    assert!(!image.data.is_empty());

    let snapshot = recorder.take();
    assert!(snapshot.state.0 > 0);
    assert!(snapshot.state.1 > 0);
    assert!(snapshot.lookups.values().copied().sum::<usize>() > 0);
    state.close().await;
}
