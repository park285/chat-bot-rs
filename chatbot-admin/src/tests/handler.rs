use chatbot_state::testsupport::logs::Logs;
use http::StatusCode;

use crate::fixture::{Fake, SessionFault, body_text, entry, handler, request, turn};

fn audit_fixture() -> Fake {
    Fake {
        entries: vec![
            entry(
                "session_reset",
                "admin-1",
                ["", "", ""],
                "2026-03-13T01:00:00Z",
            ),
            entry(
                "session_reset",
                "admin-1",
                ["room-1", "thread-1", "user-1"],
                "2026-03-13T01:01:00Z",
            ),
            entry(
                "session_reset",
                "admin-1",
                ["", "", "user-2"],
                "2026-03-13T01:02:00Z",
            ),
        ],
        ..Fake::default()
    }
}

fn assert_contains(body: &str, wanted: &[&str]) {
    for want in wanted {
        assert!(body.contains(want), "body missing {want}: {body}");
    }
}

#[tokio::test]
async fn unauthorized_status_is_denied_and_logged_without_status_key() {
    let (logs, _guard) = Logs::capture();
    let response = handler(Fake::default(), 10)
        .handle(request("GET", "/admin/status", None, ""))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let lines = logs.lines("admin_request_denied");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].level, tracing::Level::WARN);
    assert_eq!(lines[0].field("path"), "/admin/status");
    assert_eq!(lines[0].field("method"), "GET");
    assert_eq!(lines[0].field("http_status"), "401");
    assert_eq!(lines[0].field("status"), "");
}

#[tokio::test]
async fn status_reports_uptime_principal_and_runtime() {
    let started = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    let admin = handler(Fake::default(), 10).started_at(started);
    let response = admin
        .handle(request("GET", "/admin/status", Some("admin-1"), ""))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = body_text(&response);
    assert_contains(
        &body,
        &[
            r#""status":"ready""#,
            r#""metricsEnabled":true"#,
            r#""adminUserId":"admin-1""#,
            r#""adminRole":"admin""#,
        ],
    );
    assert!(
        body.contains(r#""uptimeSeconds":30"#) || body.contains(r#""uptimeSeconds":31"#),
        "{body}"
    );
}

#[tokio::test]
async fn session_reset_resets_target_then_records_audit() {
    let fake = Fake::default();
    let recorded = fake.recorded();
    let body = r#"{"roomId":" room-1 ","threadId":"thread-1","userId":"user-1"}"#;
    let response = handler(fake, 10)
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            body,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_text(&response),
        r#"{"status":"ok","roomId":"room-1","threadId":"thread-1","userId":"user-1"}"#
    );
    let recorded = recorded.lock().expect("recorded");
    assert_eq!(recorded.resets.len(), 1);
    assert_eq!(recorded.resets[0].room_id, "room-1");
    assert_eq!(recorded.appended.len(), 1);
    assert_eq!(recorded.appended[0].action, "session_reset");
    assert_eq!(recorded.appended[0].admin_user_id, "admin-1");
}

#[tokio::test]
async fn session_reset_fails_closed_when_audit_append_fails() {
    let (logs, _guard) = Logs::capture();
    let fake = Fake {
        append_fails: true,
        ..Fake::default()
    };
    let recorded = fake.recorded();
    let body = r#"{"roomId":"room-1","userId":"user-1"}"#;
    let response = handler(fake, 10)
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            body,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body_text(&response),
        r#"{"status":"error","error":"admin session audit failed"}"#
    );
    assert_eq!(recorded.lock().expect("recorded").resets.len(), 0);
    assert_eq!(
        logs.field("admin_audit_append_failed", "action"),
        "session_reset"
    );
}

#[tokio::test]
async fn session_reset_maps_backend_failures() {
    for (fault, status, message) in [
        (
            SessionFault::Busy,
            StatusCode::CONFLICT,
            "session target busy",
        ),
        (
            SessionFault::Failed,
            StatusCode::INTERNAL_SERVER_ERROR,
            "admin session reset failed",
        ),
    ] {
        let fake = Fake {
            session_fault: fault,
            ..Fake::default()
        };
        let body = r#"{"roomId":"room-1","userId":"user-1"}"#;
        let response = handler(fake, 10)
            .handle(request(
                "POST",
                "/admin/sessions/reset",
                Some("operator-1"),
                body,
            ))
            .await;
        assert_eq!(response.status(), status);
        assert_eq!(
            body_text(&response),
            format!(r#"{{"status":"error","error":"{message}"}}"#)
        );
    }
}

#[tokio::test]
async fn sessions_list_previews_turns() {
    let fake = Fake {
        turns: vec![
            turn("user", &"가".repeat(140), "2026-03-13T01:00:00Z"),
            turn("assistant", "답변", "2026-03-13T01:01:00Z"),
        ],
        ..Fake::default()
    };
    let target = "/admin/sessions?roomId=room-1&threadId=thread-1&userId=user-1&limit=1";
    let response = handler(fake, 10)
        .handle(request("GET", target, Some("admin-1"), ""))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_text(&response);
    assert_contains(
        &body,
        &[
            r#""turnCount":2"#,
            r#""totalCount":2"#,
            r#""roomId":"room-1""#,
            r#""threadId":"thread-1""#,
            r#""userId":"user-1""#,
            r#""truncated":true"#,
            r#""hasMore":true"#,
            r#""contentLength":140"#,
        ],
    );
}

#[tokio::test]
async fn reset_rejects_media_type_and_oversized_bodies() {
    let admin = handler(Fake::default(), 10);
    let mut plain = request(
        "POST",
        "/admin/sessions/reset",
        Some("admin-1"),
        r#"{"roomId":"room-1"}"#,
    );
    plain
        .headers_mut()
        .insert("content-type", http::HeaderValue::from_static("text/plain"));
    assert_eq!(
        admin.handle(plain).await.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let huge = format!(r#"{{"roomId":"{}"}}"#, "a".repeat(70 << 10));
    let response = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            &huge,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body_text(&response),
        r#"{"status":"error","error":"request body too large"}"#
    );
}

#[tokio::test]
async fn reset_body_policy_matches_previous_decoder() {
    let admin = handler(Fake::default(), 1000);
    for (body, status) in [
        (
            r#"{"roomId":"room-1","userId":"u","extra":true}"#,
            StatusCode::OK,
        ),
        (
            r#"{"roomId":"room-1","userId":"u"}{"roomId":"room-2"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"roomId":"r","roomId":"s","userId":"u"}"#,
            StatusCode::BAD_REQUEST,
        ),
        ("null", StatusCode::BAD_REQUEST),
        ("", StatusCode::BAD_REQUEST),
        ("[]", StatusCode::BAD_REQUEST),
        (r#"{"roomId":null,"userId":"u"}"#, StatusCode::BAD_REQUEST),
    ] {
        let response = admin
            .handle(request(
                "POST",
                "/admin/sessions/reset",
                Some("admin-1"),
                body,
            ))
            .await;
        assert_eq!(response.status(), status, "{body}");
    }
}

#[tokio::test]
async fn audit_list_filters_since_and_pages() {
    let target = "/admin/audit?limit=1&offset=0&since=2026-03-13T01:01:00Z";
    let response = handler(audit_fixture(), 10)
        .handle(request("GET", target, Some("admin-1"), ""))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_contains(
        &body_text(&response),
        &[
            r#""totalCount":2"#,
            r#""returnedCount":1"#,
            r#""offset":0"#,
            r#""limit":1"#,
            r#""hasMore":true"#,
            r#""nextCursor":""#,
            r#""since":"2026-03-13T01:01:00Z""#,
            r#""adminRole":"admin""#,
            r#""target":{"roomId":"room-1","threadId":"thread-1","userId":"user-1"}"#,
        ],
    );
}

#[tokio::test]
async fn audit_list_encodes_empty_items_as_array() {
    let response = handler(Fake::default(), 10)
        .handle(request(
            "GET",
            "/admin/audit?limit=10&offset=0",
            Some("admin-1"),
            "",
        ))
        .await;
    let body = body_text(&response);
    assert_contains(
        &body,
        &[
            r#""items":[]"#,
            r#""returnedCount":0"#,
            r#""nextCursor":"""#,
        ],
    );
}

#[tokio::test]
async fn audit_cursor_sets_effective_offset_and_rejects_garbage() {
    let cursor = super::super::audit::encode_cursor(1);
    let target = format!("/admin/audit?limit=1&cursor={cursor}");
    let response = handler(audit_fixture(), 10)
        .handle(request("GET", &target, Some("admin-1"), ""))
        .await;
    assert_contains(
        &body_text(&response),
        &[r#""totalCount":3"#, r#""returnedCount":1"#, r#""offset":1"#],
    );
    let bad = handler(audit_fixture(), 10)
        .handle(request(
            "GET",
            "/admin/audit?cursor=bad-cursor",
            Some("admin-1"),
            "",
        ))
        .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_text(&bad),
        r#"{"status":"error","error":"resolve effective offset: cursor is invalid"}"#
    );
}

#[tokio::test]
async fn analytics_requires_viewer_and_one_known_window() {
    for (query, user, method, status, reads) in [
        ("window=24h", None, "GET", 401, 0),
        ("window=24h", Some("absent"), "GET", 401, 0),
        ("window=24h", Some("viewer-1"), "GET", 200, 1),
        ("window=7d", Some("viewer-1"), "GET", 200, 1),
        ("window=30d", Some("viewer-1"), "GET", 200, 1),
        ("window=1y", Some("viewer-1"), "GET", 400, 0),
        ("window=24h&window=7d", Some("viewer-1"), "GET", 400, 0),
        (
            "window=24h&provider=secret",
            Some("viewer-1"),
            "GET",
            400,
            0,
        ),
        ("window=24h", Some("viewer-1"), "POST", 405, 0),
    ] {
        let fake = Fake::default();
        let recorded = fake.recorded();
        let target = format!("/admin/analytics?{query}");
        let response = handler(fake, 10)
            .handle(request(method, &target, user, ""))
            .await;
        assert_eq!(response.status().as_u16(), status, "{query} {method}");
        assert_eq!(recorded.lock().expect("recorded").analytics_reads, reads);
    }
}

#[tokio::test]
async fn analytics_failure_is_unavailable_and_not_cached() {
    let fake = Fake {
        analytics_fails: true,
        ..Fake::default()
    };
    let response = handler(fake, 10)
        .handle(request(
            "GET",
            "/admin/analytics?window=24h",
            Some("viewer-1"),
            "",
        ))
        .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        body_text(&response),
        r#"{"status":"error","error":"analytics unavailable"}"#
    );
}

#[tokio::test]
async fn rate_limited_requests_get_json_and_retry_after() {
    let admin = handler(Fake::default(), 1);
    let first = admin
        .handle(request("GET", "/admin/status", Some("admin-1"), ""))
        .await;
    assert_eq!(first.status(), StatusCode::OK);
    let limited = admin
        .handle(request("GET", "/admin/status", Some("admin-1"), ""))
        .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers()["retry-after"], "90");
    assert_eq!(
        body_text(&limited),
        r#"{"status":"error","error":"Too Many Requests"}"#
    );
    let gate = crate::fixture::authorizer(1);
    let headers = request("GET", "/ready/runtime", Some("admin-1"), "")
        .headers()
        .clone();
    assert!(gate.admit(&headers, super::super::Role::Viewer).is_ok());
    let denied = gate
        .admit(&headers, super::super::Role::Viewer)
        .expect_err("second request limited");
    assert_eq!(denied.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn unknown_admin_paths_spend_budget_then_miss() {
    let admin = handler(Fake::default(), 1);
    let missing = admin
        .handle(request("GET", "/admin/unknown", Some("viewer-1"), ""))
        .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.body().len(), 0);
    let limited = admin
        .handle(request("GET", "/admin/status", Some("viewer-1"), ""))
        .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    let outside = admin
        .handle(request("GET", "/other", Some("viewer-1"), ""))
        .await;
    assert_eq!(outside.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn status_reports_live_draw_counters_from_metrics() {
    let metrics = std::sync::Arc::new(chatbot_platform::observability::Metrics::default());
    let admin = handler(Fake::default(), 10).with_metrics(std::sync::Arc::clone(&metrics));
    metrics.observe_draw(chatbot_platform::observability::DrawOutcome::Accepted);
    metrics.observe_draw(chatbot_platform::observability::DrawOutcome::Accepted);
    metrics.observe_draw(chatbot_platform::observability::DrawOutcome::QueueFull);
    let response = admin
        .handle(request("GET", "/admin/status", Some("admin-1"), ""))
        .await;
    assert_contains(
        &body_text(&response),
        &[r#""drawCounters":{"acceptedCount":2,"queueFullCount":1}"#],
    );
}

#[tokio::test]
async fn denied_requests_never_log_credentials_or_raw_identifiers() {
    let (logs, _guard) = Logs::capture();
    let admin = handler(Fake::default(), 10);
    let mut wrong = request("GET", "/admin/status", Some("unlisted-user-77"), "");
    wrong.headers_mut().insert(
        super::super::HEADER_ADMIN_TOKEN,
        http::HeaderValue::from_static("guessed-value-91"),
    );
    assert_eq!(admin.handle(wrong).await.status(), StatusCode::UNAUTHORIZED);
    let unknown = request("GET", "/admin/status", Some("unlisted-user-77"), "");
    assert_eq!(
        admin.handle(unknown).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let reset = request("POST", "/admin/sessions/reset", Some("viewer-1"), "{}");
    assert_eq!(admin.handle(reset).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(logs.count("admin_request_denied"), 3);
    logs.assert_absent(&[
        crate::fixture::TOKEN,
        "guessed-value-91",
        "unlisted-user-77",
    ]);
}
