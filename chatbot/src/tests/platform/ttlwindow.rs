use std::sync::Arc;
use std::time::Duration;

use chatbot_service::commands::help::CardGate;
use chatbot_state::testsupport::valkey;
use chatbot_valkey::ttlwindow::ValkeyStore;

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

#[tokio::test]
async fn one_card_batch_per_user_and_room_survives_a_restart() {
    let Some(mut connection) = valkey::connect().await else {
        return;
    };
    let room = valkey::key("room");
    let first = ValkeyStore::new(connection.clone());
    assert!(
        first
            .allow(&format!("\t{room} "), " user\n")
            .await
            .expect("first")
    );
    let restarted = ValkeyStore::new(connection.clone());
    assert!(!restarted.allow(&room, "user").await.expect("same window"));
    assert!(
        restarted
            .allow(&room, "other-user")
            .await
            .expect("other user")
    );
    assert!(
        restarted
            .allow(&format!("{room}-other"), "user")
            .await
            .expect("other room")
    );
    let token: Vec<u8> = redis::cmd("GET")
        .arg(format!("chatbot:question-help-cards:{{{room}}}:user"))
        .query_async(&mut connection)
        .await
        .expect("read trimmed card key");
    assert_eq!(token, b"1");
}

#[tokio::test]
async fn card_window_lasts_one_minute_and_allows_a_new_batch_after_expiry() {
    let Some(mut connection) = valkey::connect().await else {
        return;
    };
    let room = valkey::key("room");
    let gate = ValkeyStore::new(connection.clone());
    let key = format!("chatbot:question-help-cards:{{{room}}}:user");
    assert!(gate.allow(&room, "user").await.expect("first"));
    assert!(!gate.allow(&room, "user").await.expect("held"));
    let ttl: i64 = redis::cmd("PTTL")
        .arg(&key)
        .query_async(&mut connection)
        .await
        .expect("read default window ttl");
    assert!((55_000..=60_000).contains(&ttl), "PTTL = {ttl}");
    let expired: bool = redis::cmd("PEXPIRE")
        .arg(&key)
        .arg(0)
        .query_async(&mut connection)
        .await
        .expect("expire card window");
    assert!(expired);
    assert!(gate.allow(&room, "user").await.expect("after expiry"));
}

#[tokio::test]
async fn concurrent_requests_get_exactly_one_batch() {
    let Some(connection) = valkey::connect().await else {
        return;
    };
    let room = Arc::new(valkey::key("room"));
    let shared = Arc::new(ValkeyStore::new(connection));
    let mut attempts = tokio::task::JoinSet::new();
    for _ in 0..64 {
        let (limiter, room) = (Arc::clone(&shared), Arc::clone(&room));
        attempts.spawn(async move { limiter.allow(&room, "user").await.expect("allow") });
    }
    let mut allowed = 0;
    while let Some(attempt) = attempts.join_next().await {
        allowed += usize::from(attempt.expect("attempt finished"));
    }
    assert_eq!(allowed, 1);
}
