use std::sync::atomic::Ordering;
use std::time::Duration;

use http::{Method, Request, StatusCode, header};
use tokio::time::Instant;

use super::super::close::Step;
use super::super::{BindError, RunFailure};
use super::support::{Harness, METRICS_TOKEN, PATIENCE, body, get, h3_client, http1, send, signed};

const INBOX_ROWS: &str = "SELECT count(*) FROM iris_webhook_inbox";
const NONCE_ROWS: &str = "SELECT count(*) FROM iris_nonce";

fn bearer() -> String {
    format!("Bearer {METRICS_TOKEN}")
}

#[tokio::test]
async fn signed_webhook_reaches_the_dispatcher_once_and_replays_are_rejected() {
    let harness = Harness::start(|_| {}).await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let first = signed(&authority, "message-1", body("message-1", "hello"));
    let replay = first.clone();
    assert_eq!(send(&client, first).await.status, StatusCode::OK);
    assert_eq!(harness.dispatched.wait_for(1).await, ["message:message-1"]);
    let duplicate = signed(&authority, "message-1", body("message-1", "hello"));
    assert_eq!(send(&client, duplicate).await.status, StatusCode::OK);
    assert_eq!(send(&client, replay).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(harness.count(INBOX_ROWS).await, 1);
    let metrics = send(
        &client,
        get(addresses.h3, "/metrics", &[("authorization", &bearer())]),
    )
    .await;
    let text = metrics.text();
    for line in [
        "chat_bot_webhook_requests_total 3",
        "chat_bot_webhook_accepted_total 1",
        "chat_bot_webhook_duplicates_total 1",
        "chat_bot_webhook_unauthorized_total 1",
        "chat_bot_webhook_signature_v3_validated_total 3",
    ] {
        assert!(
            text.lines().any(|candidate| candidate == line),
            "{line} missing from {text}"
        );
    }
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
    assert_eq!(harness.dispatched.ids(), ["message:message-1"]);
}

#[tokio::test]
async fn h3_admits_during_iris_outage_and_recovery_wakes_long_poll_once() {
    let iris = std::sync::Arc::new(super::support::Probe::default());
    iris.failing.store(true, Ordering::SeqCst);
    let harness = Harness::start_with(
        |settings| {
            settings.inbox.poll_interval = Duration::from_hours(1);
            settings.ready.cache_ttl = Duration::from_millis(200);
        },
        |parts| parts.iris = iris.clone(),
    )
    .await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    for id in ["old", "queued"] {
        let request = signed(&authority, id, body(id, "hello"));
        assert_eq!(send(&client, request).await.status, StatusCode::OK);
    }
    let before = iris.pings.load(Ordering::SeqCst);
    tokio::time::timeout(PATIENCE, async {
        while iris.pings.load(Ordering::SeqCst) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("failed probe after admission");
    let pending = "SELECT count(*) FROM iris_webhook_inbox WHERE status='pending' AND attempts=0";
    assert_eq!(harness.count(pending).await, 2);
    assert_eq!(harness.dispatched.ids(), [] as [String; 0]);
    let age =
        "UPDATE iris_webhook_inbox SET created_at=created_at-60000 WHERE message_id='message:old'";
    assert_eq!(harness.state.exec(age, vec![]).await.expect("age row"), 1);
    harness.clients.valkey.failing.store(true, Ordering::SeqCst);
    iris.failing.store(false, Ordering::SeqCst);
    assert_eq!(harness.dispatched.wait_for(1).await, ["message:queued"]);
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
    assert_eq!(harness.dispatched.ids(), ["message:queued"]);
}

#[tokio::test]
async fn webhook_rejections_have_no_side_effects() {
    let harness = Harness::start(|_| {}).await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let mut altered = signed(&authority, "altered", body("altered", "original"));
    *altered.body_mut() = body("altered", "changed");
    assert_eq!(
        send(&client, altered).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(harness.count(NONCE_ROWS).await, 0);
    let mismatched = signed(&authority, "header-id", body("body-id", "hello"));
    assert_eq!(
        send(&client, mismatched).await.status,
        StatusCode::BAD_REQUEST
    );
    let malformed = signed(&authority, "message-2", b"{not json".to_vec());
    assert_eq!(
        send(&client, malformed).await.status,
        StatusCode::BAD_REQUEST
    );
    let mut unsigned = signed(&authority, "message-3", body("message-3", "hello"));
    unsigned.headers_mut().remove("x-iris-signature");
    assert_eq!(
        send(&client, unsigned).await.status,
        StatusCode::UNAUTHORIZED
    );
    let mut wrong_type = signed(&authority, "message-4", body("message-4", "hello"));
    wrong_type.headers_mut().insert(
        header::CONTENT_TYPE,
        "text/plain".parse().expect("content type"),
    );
    assert_eq!(
        send(&client, wrong_type).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let mut method = get(addresses.h3, "/webhook/iris", &[]);
    *method.method_mut() = Method::PUT;
    assert_eq!(
        send(&client, method).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(harness.count(INBOX_ROWS).await, 0);
    assert_eq!(harness.dispatched.ids(), Vec::<String>::new());
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}

#[tokio::test]
async fn slow_h3_body_times_out_without_nonce_or_admission() {
    let harness = Harness::start(|settings| {
        settings.http.read = Duration::from_millis(1);
        settings.inbox.max_body_bytes = 64 << 20;
    })
    .await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let large = body("message-slow", &"x".repeat(1_100_000));
    let reply = send(&client, signed(&authority, "message-slow", large)).await;
    assert_eq!(reply.status, StatusCode::REQUEST_TIMEOUT);
    assert_eq!(reply.text(), "");
    assert_eq!(harness.count(NONCE_ROWS).await, 0);
    assert_eq!(harness.count(INBOX_ROWS).await, 0);
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}

#[tokio::test]
async fn health_ready_and_unknown_routes_answer_with_fixed_bodies() {
    let harness = Harness::start(|_| {}).await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let health = send(&client, get(addresses.h3, "/health", &[])).await;
    assert_eq!(
        (health.status, health.text()),
        (StatusCode::OK, r#"{"status":"ok"}"#.to_owned())
    );
    assert_eq!(health.header("content-type"), Some("application/json"));
    let missing = send(&client, get(addresses.h3, "/health/", &[])).await;
    assert_eq!(
        (missing.status, missing.text()),
        (StatusCode::NOT_FOUND, "404 page not found\n".to_owned())
    );
    assert_eq!(missing.header("x-content-type-options"), Some("nosniff"));
    let encoded = send(&client, get(addresses.h3, "/%68ealth", &[])).await;
    assert_eq!(encoded.status, StatusCode::OK);
    let unclean = send(&client, get(addresses.h3, "//health?a=b", &[])).await;
    assert_eq!(
        (unclean.status, unclean.header("location")),
        (StatusCode::TEMPORARY_REDIRECT, Some("/health?a=b"))
    );
    let deadline = Instant::now() + PATIENCE;
    let mut ready = send(&client, get(addresses.h3, "/ready", &[])).await;
    while ready.status != StatusCode::OK && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
        ready = send(&client, get(addresses.h3, "/ready", &[])).await;
    }
    assert_eq!(
        (ready.status, ready.text()),
        (StatusCode::OK, r#"{"status":"ready"}"#.to_owned())
    );
    harness.clients.iris.failing.store(true, Ordering::SeqCst);
    let runtime = send(&client, get(addresses.h3, "/ready/runtime", &[])).await;
    assert_eq!(runtime.status, StatusCode::OK);
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}

#[tokio::test]
async fn h3_close_forces_a_stuck_request_after_the_grace_period() {
    let iris = std::sync::Arc::new(super::support::Probe::default());
    iris.stalled.store(true, Ordering::SeqCst);
    let harness = Harness::start_with(
        |settings| {
            settings.http.shutdown = Duration::from_millis(20);
            settings.ready.timeout = Duration::from_secs(30);
        },
        |parts| parts.iris = iris.clone(),
    )
    .await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    tokio::time::timeout(PATIENCE, async {
        while iris.pings.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("warmer entered the stalled Iris probe");
    let (parts, _) = get(addresses.h3, "/ready/runtime", &[]).into_parts();
    let head = Request::from_parts(
        parts,
        http_body_util::Empty::<tokio_util::bytes::Bytes>::new(),
    );
    let pending =
        tokio::spawn(async move { client.send(head).await.map(|response| response.head.status) });
    let readiness = &harness.app.ingress.readiness;
    tokio::time::timeout(PATIENCE, readiness.reader_waiting.notified())
        .await
        .expect("runtime request joined the blocked refresh");
    assert_eq!(iris.pings.load(Ordering::SeqCst), 1);
    assert!(!pending.is_finished());
    let started = Instant::now();
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("forced close is a successful close");
    assert!(started.elapsed() < PATIENCE);
    let outcome = tokio::time::timeout(PATIENCE, pending)
        .await
        .expect("stuck request ends")
        .expect("request task");
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(iris.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn warmer_panic_fails_the_run_and_closes_clients() {
    let iris = std::sync::Arc::new(super::support::Probe {
        panic_on_ping: true,
        ..super::support::Probe::default()
    });
    let harness = Harness::start_with(|_| {}, |parts| parts.iris = iris.clone()).await;
    let error = tokio::time::timeout(PATIENCE, harness.app.wait(std::future::pending()))
        .await
        .expect("warmer failure ends the run")
        .expect_err("panic is fatal");
    assert!(matches!(error.failure(), Some(RunFailure::WarmerStopped)));
    assert!(error.close().is_none(), "{error}");
    assert!(harness.app.runtime.is_cancelled());
    assert!(iris.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn ready_warmer_panic_survives_simultaneous_shutdown_and_cleanup_failure() {
    let harness = Harness::start_with(
        |_| {},
        |parts| {
            parts.iris = std::sync::Arc::new(super::support::Probe {
                panic_on_ping: true,
                ..super::support::Probe::default()
            });
            parts
                .drains
                .push(super::super::Drain::new("bot", |_| async {
                    Err("bot cleanup failed".into())
                }));
        },
    )
    .await;
    tokio::time::timeout(PATIENCE, harness.app.warmer_failed.cancelled())
        .await
        .expect("warmer panic");
    let error = harness
        .app
        .wait(async {})
        .await
        .expect_err("panic and cleanup");
    assert!(matches!(error.failure(), Some(RunFailure::WarmerStopped)));
    assert!(
        error
            .close()
            .expect("cleanup failure")
            .to_string()
            .contains("bot cleanup failed")
    );
}

#[tokio::test]
async fn shutdown_that_wins_the_select_still_reports_a_concurrent_warmer_failure() {
    let harness = Harness::start(|_| {}).await;
    let app = &harness.app;
    let error = app
        .wait(async { app.warmer_failed.cancel() })
        .await
        .expect_err("concurrent failure");
    assert!(matches!(error.failure(), Some(RunFailure::WarmerStopped)));
    assert!(error.close().is_none(), "{error}");
}

#[tokio::test]
async fn normal_shutdown_cancels_the_warmer_without_reporting_failure() {
    let harness = Harness::start(|_| {}).await;
    harness.app.wait(async {}).await.expect("clean shutdown");
    assert!(!harness.app.warmer_failed.is_cancelled());
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn inbox_failure_cancels_runtime_work_and_ends_the_run() {
    let harness = Harness::start(|_| {}).await;
    harness.app.listen().await.expect("listen");
    let app = std::sync::Arc::clone(&harness.app);
    let running = tokio::spawn(async move { app.wait(std::future::pending::<()>()).await });
    harness.app.inbox.fail("webhook_inbox_consumer");
    let error = tokio::time::timeout(PATIENCE, running)
        .await
        .expect("run ends")
        .expect("run task")
        .expect_err("inbox failure ends the run");
    assert!(
        matches!(
            error.failure(),
            Some(RunFailure::InboxFailed(reason))
                if reason == "required inbox loop exited: webhook_inbox_consumer"
        ),
        "{error}"
    );
    assert!(error.close().is_none(), "{error}");
    assert!(harness.app.runtime.is_cancelled());
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn h3_server_stopping_on_its_own_fails_the_run() {
    let harness = Harness::start(|_| {}).await;
    harness.app.listen().await.expect("listen");
    let app = std::sync::Arc::clone(&harness.app);
    let running = tokio::spawn(async move { app.wait(std::future::pending::<()>()).await });
    harness.app.servers.exited.cancel();
    let error = tokio::time::timeout(PATIENCE, running)
        .await
        .expect("run ends")
        .expect("run task")
        .expect_err("an h3 server that stops by itself ends the run with a failure");
    assert!(
        matches!(error.failure(), Some(RunFailure::IngressStopped)),
        "{error}"
    );
    assert!(error.close().is_none(), "{error}");
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn metrics_require_the_bearer_token_on_both_listeners() {
    let harness = Harness::start(|_| {}).await;
    let addresses = harness.app.listen().await.expect("listen");
    let listener = addresses.metrics.expect("metrics listener");
    let client = h3_client(&harness.identity, addresses.h3);
    let denied = send(
        &client,
        get(
            addresses.h3,
            "/metrics",
            &[("authorization", "Bearer nope")],
        ),
    )
    .await;
    assert_eq!(
        (denied.status, denied.text()),
        (StatusCode::UNAUTHORIZED, "Unauthorized\n".to_owned())
    );
    assert_eq!(denied.header("www-authenticate"), Some("Bearer"));
    let anonymous = http1(listener, "/metrics", None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let scraped = http1(listener, "/metrics", Some(&bearer())).await;
    assert_eq!(scraped.status, StatusCode::OK);
    assert_eq!(
        scraped.header("content-type"),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    assert!(
        scraped
            .text()
            .contains("# TYPE chat_bot_worker_inbox_transitions_total counter")
    );
    let workers = http1(listener, "/diagnostics/workers", Some(&bearer())).await;
    assert_eq!(workers.header("content-type"), Some("application/json"));
    assert!(
        workers.text().contains("\"webhook_inbox\""),
        "{}",
        workers.text()
    );
    assert_eq!(
        http1(listener, "/health", Some(&bearer())).await.status,
        StatusCode::NOT_FOUND
    );
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}

#[tokio::test]
async fn disabled_public_metrics_are_not_routed_on_h3() {
    let harness = Harness::start(|settings| settings.metrics.public = false).await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let reply = send(
        &client,
        get(addresses.h3, "/metrics", &[("authorization", &bearer())]),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}

#[tokio::test]
async fn listener_failure_closes_workers_and_resources() {
    let harness = Harness::start(|settings| {
        settings.metrics.listen = Some("127.0.0.1:not-a-port".to_owned());
    })
    .await;
    let error = harness.app.listen().await.expect_err("listener must fail");
    assert!(
        matches!(
            error.failure(),
            Some(RunFailure::Bind(BindError::Metrics { .. }))
        ),
        "{error}"
    );
    assert!(error.close().is_none(), "{error}");
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
    assert!(harness.clients.valkey.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn shutdown_signal_closes_the_running_app() {
    let harness = Harness::start(|_| {}).await;
    let app = std::sync::Arc::clone(&harness.app);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        app.run(async {
            let _ = stopped.await;
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    stop.send(()).expect("signal shutdown");
    running.await.expect("run task").expect("run");
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
    assert!(harness.clients.valkey.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn assembled_close_plan_follows_the_stage_order() {
    let harness = Harness::start(|_| {}).await;
    let names = |steps: &[Step]| steps.iter().map(|step| step.name).collect::<Vec<_>>();
    let plan = &harness.app.plan;
    assert_eq!(names(&plan.ingress), ["h3 ingress"]);
    assert_eq!(names(&plan.admission), ["webhook admission"]);
    assert_eq!(names(&plan.workers), ["webhook inbox"]);
    assert_eq!(
        names(&plan.outputs),
        ["webhook inbox settlements", "analytics writer"]
    );
    assert_eq!(
        names(&plan.resources),
        [
            "iris client",
            "state database",
            "metrics server",
            "valkey client"
        ]
    );
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
}
