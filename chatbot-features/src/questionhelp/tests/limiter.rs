use std::sync::Arc;
use std::time::Duration;

use chatbot_platform::ttlwindow::ValkeyStore;
use chatbot_state::testsupport::valkey;
use redis::aio::ConnectionManager;

use crate::questionhelp::Limiter;

const MINUTE: Duration = Duration::from_mins(1);

fn limiter(connection: &ConnectionManager, window: Duration) -> Limiter {
    Limiter::new(ValkeyStore::new(connection.clone()), window)
}

async fn read(connection: &ConnectionManager, command: &str, key: &str) -> redis::Value {
    redis::cmd(command)
        .arg(key)
        .query_async(&mut connection.clone())
        .await
        .expect("read limiter key")
}

#[tokio::test]
async fn one_card_batch_per_user_and_room_survives_a_restart() {
    let Some(connection) = valkey::connect().await else {
        return;
    };
    let room = valkey::key("room");
    let first = limiter(&connection, MINUTE);
    assert!(
        first
            .allow(&format!(" {room} "), " user ")
            .await
            .expect("first")
    );
    let restarted = limiter(&connection, MINUTE);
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
    let key = format!("chatbot:question-help-cards:{{{room}}}:user");
    assert_eq!(
        read(&connection, "GET", &key).await,
        redis::Value::BulkString(b"1".to_vec())
    );
}

#[tokio::test]
async fn the_window_expires_and_zero_means_the_default() {
    let Some(connection) = valkey::connect().await else {
        return;
    };
    let room = valkey::key("room");
    let short = limiter(&connection, Duration::from_millis(200));
    assert!(short.allow(&room, "user").await.expect("first"));
    assert!(!short.allow(&room, "user").await.expect("held"));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(short.allow(&room, "user").await.expect("after expiry"));
    let defaulted = limiter(&connection, Duration::ZERO);
    assert!(
        defaulted
            .allow(&room, "fresh")
            .await
            .expect("default window")
    );
    let key = format!("chatbot:question-help-cards:{{{room}}}:fresh");
    let redis::Value::Int(ttl) = read(&connection, "PTTL", &key).await else {
        panic!("PTTL is an integer");
    };
    assert!(ttl > 1_000 && ttl <= 60_000, "PTTL = {ttl}");
}

#[tokio::test]
async fn concurrent_requests_get_exactly_one_batch() {
    let Some(connection) = valkey::connect().await else {
        return;
    };
    let room = Arc::new(valkey::key("room"));
    let shared = Arc::new(limiter(&connection, MINUTE));
    let attempts: Vec<_> = (0..64)
        .map(|_| {
            let (limiter, room) = (Arc::clone(&shared), Arc::clone(&room));
            tokio::spawn(async move { limiter.allow(&room, "user").await.expect("allow") })
        })
        .collect();
    let mut allowed = 0;
    for attempt in attempts {
        allowed += usize::from(attempt.await.expect("attempt finished"));
    }
    assert_eq!(allowed, 1);
}
