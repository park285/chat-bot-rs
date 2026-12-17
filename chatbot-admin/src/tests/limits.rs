use std::time::{Duration, Instant};

use chatbot_state::session::Session;
use http::StatusCode;

use super::super::query::MAX_QUERY_BYTES;
use super::super::ratelimit::RateLimiter;
use super::super::{Paging, Target, preview_text, render_session_chat};
use crate::fixture::{Fake, body_text, handler, request, turn};

const GENEROUS: Duration = Duration::from_secs(5);

#[test]
fn limiter_counts_per_window_and_resets() {
    let limiter = RateLimiter::new(2, Duration::from_mins(1)).expect("limiter");
    let start = Instant::now();
    assert!(limiter.allow_at("admin-1", start));
    assert!(limiter.allow_at("admin-1", start));
    assert!(!limiter.allow_at("admin-1", start));
    assert!(limiter.allow_at("admin-2", start));
    assert!(limiter.allow_at("admin-1", start + Duration::from_mins(2)));
    assert!(!limiter.allow_at(" ", start));
}

#[test]
fn limiter_rejects_unusable_settings() {
    assert!(RateLimiter::new(0, Duration::from_mins(1)).is_none());
    assert!(RateLimiter::new(1, Duration::ZERO).is_none());
}

#[test]
fn limiter_memory_stays_bounded_under_distinct_identities() {
    let limiter = RateLimiter::new(1, Duration::from_mins(1)).expect("limiter");
    let now = Instant::now();
    let started = Instant::now();
    for index in 0..50_000 {
        assert!(limiter.allow_at(&format!("identity-{index}"), now));
    }
    assert_eq!(limiter.tracked(), 10_000);
    assert!(started.elapsed() < GENEROUS, "{:?}", started.elapsed());
    assert!(
        limiter.allow_at("identity-0", now),
        "evicted identities start a new window"
    );
}

#[test]
fn limiter_prunes_idle_identities_after_ttl() {
    let limiter = RateLimiter::bounded(1, Duration::from_secs(1), 100).expect("limiter");
    let now = Instant::now();
    for index in 0..100 {
        limiter.allow_at(&format!("user-{index}"), now);
    }
    limiter.allow_at("late", now + Duration::from_mins(2));
    assert_eq!(limiter.tracked(), 1);
}

#[test]
fn preview_is_bounded_by_requested_characters() {
    let input = format!(
        "{}{}{}",
        " ".repeat(4 << 20),
        "가".repeat(4 << 20),
        " ".repeat(4 << 20)
    );
    let started = Instant::now();
    let preview = preview_text(&input, 120);
    assert!(started.elapsed() < GENEROUS, "{:?}", started.elapsed());
    assert!(preview.truncated);
    assert_eq!(preview.text.chars().count(), 120);
}

#[tokio::test]
async fn oversized_queries_are_rejected_before_parsing() {
    let admin = handler(Fake::default(), 1000);
    let target = format!(
        "/admin/sessions?roomId=r&userId=u&pad={}",
        "x".repeat(MAX_QUERY_BYTES)
    );
    let response = admin
        .handle(request("GET", &target, Some("admin-1"), ""))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_text(&response),
        r#"{"status":"error","error":"query too long"}"#
    );
}

#[tokio::test]
async fn session_pages_are_capped_in_count_and_bytes() {
    let content = "가".repeat(4 << 10);
    let fake = Fake {
        turns: (0..2_000)
            .map(|_| turn("user", &content, "2026-03-13T01:00:00Z"))
            .collect(),
        ..Fake::default()
    };
    let target = "/admin/sessions?roomId=r&userId=u&limit=1000000";
    let started = Instant::now();
    let response = handler(fake, 1000)
        .handle(request("GET", target, Some("admin-1"), ""))
        .await;
    assert!(started.elapsed() < GENEROUS, "{:?}", started.elapsed());
    let body = body_text(&response);
    assert!(
        body.contains(r#""limit":50"#) && body.contains(r#""returnedCount":50"#),
        "{}",
        &body[..200]
    );
    assert!(body.len() < 64 << 10, "{}", body.len());
}

#[tokio::test]
async fn audit_pages_are_capped() {
    let response = handler(Fake::default(), 1000)
        .handle(request(
            "GET",
            "/admin/audit?limit=999999",
            Some("admin-1"),
            "",
        ))
        .await;
    assert!(body_text(&response).contains(r#""limit":200"#));
}

#[test]
fn chat_session_render_is_capped() {
    let content = "a".repeat(16 << 10);
    let session = Session {
        revision: chatbot_state::session::SessionRevision::default(),
        summary: String::new(),
        turns: (0..2_000)
            .map(|_| turn("assistant", &content, "2026-03-13T01:00:00Z"))
            .collect(),
    };
    let paging = Paging {
        limit: 50,
        offset: 0,
        since: None,
    };
    let started = Instant::now();
    let target = Target::parse("room", "", "user").expect("target");
    let text = render_session_chat(&target, &session, &paging);
    assert!(started.elapsed() < GENEROUS, "{:?}", started.elapsed());
    assert_eq!(text.lines().count(), 51);
    assert!(text.len() < 50 * 200, "{}", text.len());
}
