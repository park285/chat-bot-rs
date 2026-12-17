use std::time::Duration;

use super::{assert_lines, render};
use crate::observability::Metrics;
use crate::observability::emoticon::Observer;
use crate::observability::labels::{CachePath, Eviction, LoadOutcome, Lookup};

#[test]
fn empty_emoticon_metrics_expose_zero_gauges_and_family_headers() {
    let metrics = Metrics::default();
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            "# TYPE chat_bot_emoticon_cache_requests_total counter",
            "# TYPE chat_bot_emoticon_cache_evictions_total counter",
            "# TYPE chat_bot_emoticon_load_duration_seconds histogram",
            "chat_bot_emoticon_cache_entries 0",
            "chat_bot_emoticon_cache_bytes 0",
        ],
    );
    assert!(!text.contains("chat_bot_emoticon_cache_requests_total{"));
    assert!(!text.contains("chat_bot_emoticon_cache_evictions_total{"));
    assert!(!text.contains("chat_bot_emoticon_load_duration_seconds_count{"));
}

#[test]
fn emoticon_observations_render_all_label_combinations_and_gauges() {
    let metrics = Metrics::default();
    for path in CachePath::ALL {
        for lookup in Lookup::ALL {
            metrics.observe_emoticon_lookup(*path, *lookup);
        }
        for outcome in LoadOutcome::ALL {
            metrics.observe_emoticon_load(*path, *outcome, Duration::from_micros(500));
        }
    }
    for eviction in Eviction::ALL {
        metrics.observe_emoticon_eviction(*eviction);
    }
    metrics.observe_emoticon_cache_state(12, 65_536);
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_emoticon_cache_requests_total{path="request",result="hit"} 1"#,
            r#"chat_bot_emoticon_cache_requests_total{path="request",result="miss"} 1"#,
            r#"chat_bot_emoticon_cache_requests_total{path="prewarm",result="hit"} 1"#,
            r#"chat_bot_emoticon_cache_requests_total{path="prewarm",result="miss"} 1"#,
            r#"chat_bot_emoticon_cache_evictions_total{reason="bytes"} 1"#,
            r#"chat_bot_emoticon_load_duration_seconds_bucket{outcome="loaded",path="request",le="0.0005"} 1"#,
            r#"chat_bot_emoticon_load_duration_seconds_count{outcome="loaded",path="request"} 1"#,
            r#"chat_bot_emoticon_load_duration_seconds_sum{outcome="loaded",path="request"} 0.0005"#,
            "chat_bot_emoticon_cache_entries 12",
            "chat_bot_emoticon_cache_bytes 65536",
        ],
    );
    for eviction in Eviction::ALL {
        let line = format!(
            r#"chat_bot_emoticon_cache_evictions_total{{reason="{}"}} 1"#,
            eviction.as_str()
        );
        assert!(text.lines().any(|candidate| candidate == line), "{line}");
    }
}
