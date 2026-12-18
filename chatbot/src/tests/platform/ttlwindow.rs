use std::time::Duration;

use chatbot_platform::ttlwindow::ValkeyStore;
use chatbot_state::testsupport::valkey;

const MINUTE: Duration = Duration::from_mins(1);

#[tokio::test]
async fn reserve_holds_the_window_and_release_only_frees_its_own_token() {
    let Some(connection) = valkey::connect().await else {
        return;
    };
    let store = ValkeyStore::new(connection.clone());
    let key = valkey::key("chatbot:ttl-window");
    assert!(
        store
            .reserve(&key, "first", MINUTE)
            .await
            .expect("reserve first")
    );
    assert!(
        !store
            .reserve(&key, "second", MINUTE)
            .await
            .expect("reserve second")
    );
    let ttl: i64 = redis::cmd("PTTL")
        .arg(&key)
        .query_async(&mut connection.clone())
        .await
        .expect("read window ttl");
    assert!(ttl > 0 && ttl <= 60_000, "PTTL = {ttl}");
    store.release(&key, "first").await.expect("release first");
    assert!(
        store
            .reserve(&key, "third", MINUTE)
            .await
            .expect("reserve third")
    );
    store
        .release(&key, "first")
        .await
        .expect("release stale first");
    let kept: Option<String> = redis::cmd("GET")
        .arg(&key)
        .query_async(&mut connection.clone())
        .await
        .expect("read window owner");
    assert_eq!(kept.as_deref(), Some("third"));
}
