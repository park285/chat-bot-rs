use std::time::Duration;

use super::{Fixture, assert_contains};

#[test]
fn applies_exact_worker_profile() {
    let workers = Fixture::new().config().workers;
    let (inbox, command, draw) = (workers.inbox, workers.command, workers.draw);
    assert_eq!(workers.profile.profile().profile_id, "chatbotrs-test");
    assert_eq!(
        (
            inbox.workers,
            inbox.prefetch_capacity,
            inbox.attempt_timeout,
            inbox.finalize_capacity
        ),
        (16, 128, Duration::from_mins(2), 144)
    );
    assert_eq!(
        (
            command.workers,
            command.queue_capacity,
            command.finalize_capacity
        ),
        (10, 100, 110)
    );
    assert_eq!(
        (command.ask_timeout, command.stock_timeout),
        (Duration::from_secs(255), Duration::from_mins(4))
    );
    assert_eq!(
        (
            draw.enabled,
            draw.pool.finalize_concurrency,
            draw.pool.finalize_capacity,
            draw.primary_timeout
        ),
        (true, 2, 34, Duration::ZERO)
    );
    assert_eq!(
        (workers.compaction.attempt_timeout, workers.shutdown_timeout),
        (Duration::from_secs(20), Duration::from_secs(30))
    );
}

#[test]
fn processing_lease_must_exceed_the_complete_envelope() {
    for (lease, accepted) in [
        ("1890001", true),
        ("1890000", false),
        ("1889999", false),
        ("1380001", false),
        ("735001", false),
    ] {
        let mut fixture = Fixture::new();
        fixture.edit_profile(
            "\"processing_lease_ms\": 1920000",
            &format!("\"processing_lease_ms\": {lease}"),
        );
        let result = fixture.load();
        if accepted {
            result.unwrap_or_else(|error| panic!("{lease}: {error}"));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("must exceed the longest queue plus attempt plus cleanup envelope"),
                "{lease}: {error}"
            );
        }
    }
}

#[test]
fn rejects_unknown_settings_members() {
    let mut fixture = Fixture::new();
    fixture.edit_profile(
        "\"cleanup_timeout_ms\": 5000",
        "\"cleanup_timeout_ms\": 5000, \"finalize_capacity\": 66",
    );
    let failures = fixture.failures();
    assert_contains(&failures, "apply stack worker profile: ");
    assert_contains(&failures, "finalize_capacity");
}

type ProfileEdit = (&'static str, &'static str, &'static str);

const UNSAFE_BUDGETS: [ProfileEdit; 10] = [
    (
        "\"stock_timeout_ms\": 240000",
        "\"stock_timeout_ms\": 239999",
        "command.stock_timeout_ms must cover the 240000ms Toss request and rendering budget",
    ),
    (
        "\"cleanup_timeout_ms\": 15000, \"primary_timeout_ms\"",
        "\"cleanup_timeout_ms\": 2999, \"primary_timeout_ms\"",
        "draw.cleanup_timeout_ms must cover the quota release timeout",
    ),
    (
        "\"terminal_retention_ms\": 691200000",
        "\"terminal_retention_ms\": 604800000",
        "webhook_inbox.terminal_retention_ms must be in 604800001..2592000000",
    ),
    (
        "\"primary_timeout_ms\": 0",
        "\"primary_timeout_ms\": null",
        "draw.primary_timeout_ms must be present and non-negative",
    ),
    (
        "\"milliseconds\": 20000",
        "\"milliseconds\": 14999",
        "compaction.attempt_timeout must be at least 15000ms",
    ),
    (
        "\"poll_interval_ms\": 500",
        "\"poll_interval_ms\": 0",
        "webhook_inbox.poll_interval_ms must be in 1..86400000",
    ),
    (
        "\"max_attempts\": 6",
        "\"max_attempts\": 0",
        "webhook_inbox.max_attempts must be positive",
    ),
    (
        "\"dedup_ttl_ms\": 960000",
        "\"dedup_ttl_ms\": 900000",
        "webhook_inbox.dedup_ttl_ms must outlive Iris maximum delivery horizon",
    ),
    (
        "\"claim_batch_size\": 16",
        "\"claim_batch_size\": 17",
        "webhook_inbox claim/prefetch relationship is invalid",
    ),
    (
        "\"cleanup_timeout_ms\": 5000, \"finalize_concurrency\": 2",
        "\"cleanup_timeout_ms\": 5000, \"finalize_concurrency\": 67",
        "compaction finalizer bounds are invalid",
    ),
];

#[test]
fn rejects_unsafe_budgets() {
    for (from, to, wanted) in UNSAFE_BUDGETS {
        let mut fixture = Fixture::new();
        fixture.edit_profile(from, to);
        let failures = fixture.failures();
        assert_contains(
            &failures,
            "apply stack worker profile: validate ChatBotRs worker profile: ",
        );
        assert_contains(&failures, wanted);
    }
}

#[test]
fn accepts_budget_boundaries() {
    let mut boundary = Fixture::new();
    boundary.edit_profile(
        "\"terminal_retention_ms\": 691200000",
        "\"terminal_retention_ms\": 604800001",
    );
    boundary.config();
    let mut compaction = Fixture::new();
    compaction.edit_profile("\"milliseconds\": 20000", "\"milliseconds\": 15000");
    assert_eq!(
        compaction.config().workers.compaction.attempt_timeout,
        Duration::from_secs(15)
    );
}

#[test]
fn only_draw_may_be_disabled() {
    for worker in ["webhook_inbox", "command", "summary", "compaction"] {
        let mut fixture = Fixture::new();
        fixture.disable_worker(worker);
        assert_contains(
            &fixture.failures(),
            &format!("{worker}.executor.enabled must be true"),
        );
    }
}

#[test]
fn disabled_draw_skips_image_generation_validation() {
    let mut fixture = Fixture::new();
    fixture
        .disable_worker("draw")
        .set("CHAT_PROVIDER", "deepseek")
        .set("DEEPSEEK_API_KEY", "deepseek-test-key")
        .unset("OPENAI_API_KEY")
        .set("CHAT_MODEL", "deepseek-v4-flash")
        .set("WEB_SEARCH_MODE", "disabled")
        .set("IMAGE_QUOTA_DAILY", "0")
        .set("IMAGE_GENERATION_SIZE", "not-an-image-size")
        .set("IMAGE_GENERATION_GROUNDING_TIMEOUT", "0s")
        .set("IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT", "0s");
    let config = fixture.config();
    assert!(!config.workers.draw.enabled);
    assert_eq!(
        (
            config.workers.draw.pool.workers,
            config.workers.draw.pool.queue_capacity
        ),
        (2, 32)
    );
}

#[test]
fn gemini_image_generation_settings_are_validated_when_draw_runs() {
    for (size, valid) in [
        ("1k", true),
        ("2K", true),
        ("4k", true),
        ("8K", true),
        ("1024x1536", true),
        ("2048x2048", true),
        ("512x512", true),
        ("auto", false),
        ("256x256", false),
        ("4096x4096", false),
        ("1024x1024x1", false),
    ] {
        let result = Fixture::new().set("IMAGE_GENERATION_SIZE", size).load();
        assert_eq!(result.is_ok(), valid, "gemini {size}: {result:?}");
    }
    let gemini_problems = Fixture::new()
        .set("IMAGE_GENERATION_SIZE", "1024x1536")
        .set("IMAGE_GENERATION_ASPECT_RATIO", "16:9")
        .set("IMAGE_GENERATION_THINKING_LEVEL", "low")
        .set("IMAGE_QUOTA_DAILY", "0")
        .problems();
    for wanted in [
        "IMAGE_GENERATION_ASPECT_RATIO cannot be combined with custom WxH IMAGE_GENERATION_SIZE",
        "IMAGE_GENERATION_THINKING_LEVEL must be minimal, medium, or high",
        "IMAGE_QUOTA_DAILY must be > 0 when image generation is enabled",
    ] {
        assert_contains(&gemini_problems, wanted);
    }
    let bad_ratio = Fixture::new()
        .set("IMAGE_GENERATION_ASPECT_RATIO", "7:3")
        .problems();
    assert_contains(&bad_ratio, "IMAGE_GENERATION_ASPECT_RATIO must be empty");
    let custom_gemini = Fixture::new()
        .set("IMAGE_GENERATION_SIZE", "4k")
        .set("IMAGE_GENERATION_ASPECT_RATIO", "16:9")
        .set("IMAGE_GENERATION_THINKING_LEVEL", "HIGH")
        .config();
    assert_eq!(custom_gemini.image.size, "4K");
    assert_eq!(custom_gemini.image.aspect_ratio, "16:9");
    assert_eq!(custom_gemini.image.thinking_level, "high");
}

#[test]
fn openai_image_generation_settings_are_validated_when_draw_runs() {
    for (size, valid) in [
        ("auto", true),
        ("1024x1536", true),
        ("3840x1280", true),
        ("1024x1024x1", false),
        ("1000x1000", false),
        ("3856x1296", false),
        ("3840x1264", false),
        ("640x1024", true),
        ("624x1024", false),
        ("99999999999x99999999999", false),
    ] {
        let result = Fixture::new()
            .set("IMAGE_PROVIDER", "openai")
            .set("IMAGE_GENERATION_SIZE", size)
            .load();
        assert_eq!(result.is_ok(), valid, "openai {size}: {result:?}");
    }
    let problems = Fixture::new()
        .set("IMAGE_PROVIDER", "openai")
        .set("IMAGE_GENERATION_QUALITY", "ultra")
        .set("IMAGE_GENERATION_MODERATION", "strict")
        .set("IMAGE_GENERATION_GROUNDING_TIMEOUT", "11m")
        .set("IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT", "12m")
        .set("IMAGE_QUOTA_DAILY", "0")
        .problems();
    for wanted in [
        "IMAGE_GENERATION_QUALITY must be low, medium, high, or auto",
        "IMAGE_GENERATION_MODERATION must be low or auto",
        "IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT must be <= IMAGE_GENERATION_GROUNDING_TIMEOUT",
        "IMAGE_GENERATION_GROUNDING_TIMEOUT must be <= draw.executor.attempt_timeout",
        "IMAGE_QUOTA_DAILY must be > 0 when image generation is enabled",
    ] {
        assert_contains(&problems, wanted);
    }
    Fixture::new()
        .set("IMAGE_PROVIDER", "openai")
        .set("IMAGE_QUOTA_DAILY", "0")
        .set("IMAGE_QUOTA_DISABLED", "true")
        .set("IMAGE_GENERATION_QUALITY", "AUTO")
        .config();
}
