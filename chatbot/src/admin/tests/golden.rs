use http::StatusCode;

use super::support::{Fake, SessionFault, body_text, handler, request};

#[tokio::test]
async fn admin_http_enforces_rfc3339_offsets_body_caps_nesting_and_query_limits() {
    let admin = handler(Fake::default(), 100);

    for bad_offset in ["2026-03-13T01:00:00+24:00", "2026-03-13T01:00:00+09:60"] {
        let target = format!("/admin/sessions?roomId=room-1&userId=user-1&since={bad_offset}");
        let response = admin
            .handle(request("GET", &target, Some("admin-1"), ""))
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad_offset}");
    }

    let long_query = format!("/admin/sessions?roomId=room-1&userId={}", "a".repeat(4200));
    let response = admin
        .handle(request("GET", &long_query, Some("admin-1"), ""))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let oversized = format!("{{{}", "x".repeat(70 * 1024));
    let response = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            &oversized,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let deep = format!(
        "{{\"roomId\":\"r\",\"userId\":\"u\",\"extra\":{}}}",
        "[".repeat(140) + &"]".repeat(140)
    );
    let response = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            &deep,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let huge_num = r#"{"roomId":"r","userId":"u","extra":1e9999}"#;
    let response = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            huge_num,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn admin_reset_trims_identifiers_and_hides_backend_error_chains() {
    let fake = Fake::default();
    let recorded = fake.recorded();
    let admin = handler(fake, 100);
    let response = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            r#"{"roomId":" room-1 ","threadId":" t-1 ","userId":" user-1 "}"#,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    {
        let resets = &recorded.lock().expect("recorded").resets;
        assert_eq!(resets.len(), 1);
        assert_eq!(resets[0].room_id, "room-1");
        assert_eq!(resets[0].thread_id_str(), "t-1");
        assert_eq!(resets[0].user_id, "user-1");
    }

    let failing = handler(
        Fake {
            session_fault: SessionFault::Failed,
            ..Fake::default()
        },
        100,
    );
    let response = failing
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("admin-1"),
            r#"{"roomId":"room-1","userId":"user-1"}"#,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let text = body_text(&response);
    assert!(!text.contains("storage"), "{text}");
}
