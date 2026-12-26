use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chatbot_observability::health::{Dependencies, ready_status_text};
use http::StatusCode;
use tokio::time::Instant;

use super::super::readiness::{Checks, IrisState, Readiness, ReadyCache, respond, warm_interval};
use super::support::Probe;

struct Fixture {
    readiness: Readiness,
    valkey: Arc<Probe>,
    iris: Arc<Probe>,
    state: Arc<Probe>,
    inbox_failed: Arc<AtomicBool>,
}

fn fixture() -> Fixture {
    let valkey = Arc::new(Probe::default());
    let iris = Arc::new(Probe::default());
    let state = Arc::new(Probe::default());
    let inbox_failed = Arc::new(AtomicBool::new(false));
    let failed = Arc::clone(&inbox_failed);
    let checks = Checks {
        dependencies: Dependencies {
            valkey: valkey.clone(),
            iris: iris.clone(),
            state: state.clone(),
        },
        runtime_failed: Box::new(move || failed.load(Ordering::SeqCst)),
    };
    Fixture {
        readiness: Readiness::new(checks, Duration::from_secs(10), Duration::from_secs(1)),
        valkey,
        iris,
        state,
        inbox_failed,
    }
}

#[test]
fn warm_interval_halves_the_cache_ttl() {
    for (ttl, want) in [
        (Duration::from_secs(1), Duration::from_millis(500)),
        (Duration::from_secs(2), Duration::from_secs(1)),
        (Duration::from_nanos(1), Duration::from_nanos(1)),
    ] {
        assert_eq!(warm_interval(ttl), want);
    }
}

#[tokio::test(start_paused = true)]
async fn ready_cache_expires_after_its_ttl() {
    let cache = ReadyCache::new(Duration::from_secs(10));
    let now = Instant::now();
    assert_eq!(cache.load(now), None);
    cache.store(now, &["iris"]);
    assert_eq!(
        cache.load(now + Duration::from_secs(10)),
        Some(vec!["iris"])
    );
    assert_eq!(
        cache.load(now + Duration::from_secs(10) + Duration::from_nanos(1)),
        None
    );
}

#[tokio::test]
async fn public_ready_never_probes_on_a_cache_miss() {
    let fixture = fixture();
    assert_eq!(fixture.readiness.public(), ["ready-cache"]);
    assert_eq!(fixture.iris.pings.load(Ordering::SeqCst), 0);
    let reply = respond(&fixture.readiness.public());
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.body().as_ref(), br#"{"status":"degraded"}"#);
}

#[tokio::test]
async fn cached_status_probes_once_and_reuses_the_snapshot() {
    let fixture = fixture();
    let none: [&str; 0] = [];
    assert_eq!(fixture.readiness.cached().await, none);
    fixture.iris.failing.store(true, Ordering::SeqCst);
    assert_eq!(fixture.readiness.cached().await, none);
    assert_eq!(fixture.iris.pings.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.readiness.public(), none);
    fixture.readiness.warm().await;
    assert_eq!(fixture.readiness.public(), ["iris"]);
}

#[tokio::test]
async fn problems_are_reported_in_check_order() {
    let fixture = fixture();
    fixture.valkey.failing.store(true, Ordering::SeqCst);
    fixture.iris.failing.store(true, Ordering::SeqCst);
    fixture.state.failing.store(true, Ordering::SeqCst);
    assert_eq!(
        fixture.readiness.evaluate().await,
        ["valkey", "iris", "state-db"]
    );
    assert_eq!(ready_status_text(&["valkey"]), "degraded");
    assert_eq!(ready_status_text(&[]), "ready");
}

#[tokio::test]
async fn inbox_failure_reaches_cached_and_public_readiness_once() {
    let fixture = fixture();
    fixture.readiness.warm().await;
    fixture.inbox_failed.store(true, Ordering::SeqCst);
    assert_eq!(fixture.readiness.public(), ["webhook-inbox"]);
    assert_eq!(fixture.readiness.cached().await, ["webhook-inbox"]);
    fixture.readiness.warm().await;
    assert_eq!(fixture.readiness.cached().await, ["webhook-inbox"]);
}

fn stalled_valkey(cache_ttl: Duration, timeout: Duration) -> Readiness {
    let valkey = Arc::new(Probe::default());
    valkey.stalled.store(true, Ordering::SeqCst);
    let checks = Checks {
        dependencies: Dependencies {
            valkey,
            iris: Arc::new(Probe::default()),
            state: Arc::new(Probe::default()),
        },
        runtime_failed: Box::new(|| false),
    };
    Readiness::new(checks, cache_ttl, timeout)
}

#[tokio::test(start_paused = true)]
async fn a_stalled_valkey_does_not_fail_iris_or_the_state_db() {
    let readiness = stalled_valkey(Duration::from_secs(10), Duration::from_secs(1));
    assert_eq!(readiness.evaluate().await, ["valkey"]);
}

#[tokio::test(start_paused = true)]
async fn the_ready_cache_ages_from_the_end_of_the_evaluation() {
    let readiness = stalled_valkey(Duration::from_secs(1), Duration::from_secs(2));
    assert_eq!(readiness.cached().await, ["valkey"]);
    assert_eq!(readiness.public(), ["valkey"]);
}

#[test]
fn iris_probe_logs_only_on_outage_transitions() {
    let state = IrisState::default();
    let failure = std::io::Error::other("iris down");
    let failures: Vec<bool> = (0..3).map(|_| state.record_failure(&failure)).collect();
    assert_eq!(failures, [true, false, false]);
    assert_eq!(state.record_success(), Some(3));
    assert_eq!(state.record_success(), None);
    assert!(state.record_failure(&failure));
}

#[tokio::test]
async fn diagnostic_http1_client_keeps_sdk_ping_but_cannot_report_reply_readiness() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listen");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut data = [0; 1024];
        let bytes = stream.read(&mut data).await.expect("request");
        assert!(
            std::str::from_utf8(&data[..bytes])
                .expect("http")
                .starts_with("GET /ready ")
        );
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .expect("response");
    });
    let client = iris_client::Client::builder()
        .base_url(format!("http://{address}"))
        .bot_token("probe-only-test")
        .transport(iris_client::TransportKind::Http1)
        .build()
        .expect("diagnostic client");
    client.ping().await.expect("diagnostic ping");
    server.await.expect("server");
    let readiness = Readiness::new(
        Checks {
            dependencies: Dependencies {
                valkey: Arc::new(Probe::default()),
                iris: Arc::new(client.clone()),
                state: Arc::new(Probe::default()),
            },
            runtime_failed: Box::new(|| false),
        },
        Duration::from_secs(1),
        Duration::from_secs(1),
    );
    assert_eq!(readiness.evaluate().await, ["iris"]);
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_cold_cache_shares_an_inflight_probe_with_other_readers_and_the_warmer() {
    let f = fixture();
    f.iris.stalled.store(true, Ordering::SeqCst);
    let ((), a, b) = tokio::join!(
        f.readiness.warm(),
        f.readiness.cached(),
        f.readiness.cached()
    );
    assert_eq!(a, ["iris"]);
    assert_eq!(a, b);
    assert_eq!(f.iris.pings.load(Ordering::SeqCst), 1);
    assert_eq!(f.state.pings.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn dependency_cache_does_not_retain_a_previous_inbox_failure() {
    let f = fixture();
    f.inbox_failed.store(true, Ordering::SeqCst);
    f.readiness.warm().await;
    assert_eq!(f.readiness.public(), ["webhook-inbox"]);
    f.inbox_failed.store(false, Ordering::SeqCst);
    let clear: [&str; 0] = [];
    assert_eq!(f.readiness.public(), clear);
    assert_eq!(f.readiness.cached().await, clear);
    assert_eq!(f.iris.pings.load(Ordering::SeqCst), 1);
}
