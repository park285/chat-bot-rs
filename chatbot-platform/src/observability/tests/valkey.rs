use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{has_line, render, render_at};
use crate::observability::{
    InfoError, MAX_INFO_BYTES, Metrics, Moment, NodeInfo, bounded_endpoint, parse_info,
};

const VALID: &str = "# Memory\r\nused_memory:101\r\nused_memory_rss:202\r\nmaxmemory:303\r\nmaxmemory_policy:noeviction\r\n\r\n# Stats\r\nevicted_keys:4\r\n\r\n# Persistence\r\naof_enabled:0\r\n\r\n# Errorstats\r\nerrorstat_OOM:count=5\r\n";

const OBSERVED: NodeInfo = NodeInfo {
    used_bytes: 101,
    rss_bytes: 202,
    limit_bytes: 303,
    evicted_keys: 4,
    oom_errors: 5,
    noeviction: true,
    aof_enabled: false,
};

#[test]
fn parses_the_info_cases() {
    let without_oom = NodeInfo {
        oom_errors: 0,
        ..OBSERVED
    };
    let cases = [
        (VALID.to_owned(), OBSERVED),
        (format!("txt:{VALID}"), OBSERVED),
        (VALID.replace("errorstat_OOM:count=5\r\n", ""), without_oom),
        (
            VALID.replace("errorstat_OOM:count=5", "errorstat_ERR:count=99"),
            without_oom,
        ),
        (
            VALID
                .replace("maxmemory:303", "maxmemory:0")
                .replace("noeviction", "allkeys-lru"),
            NodeInfo {
                limit_bytes: 0,
                noeviction: false,
                ..OBSERVED
            },
        ),
        (
            format!("{VALID}errorstat_ERR:count=10\r\n# Server\r\nredis_version:9.1.2\r\n"),
            OBSERVED,
        ),
        (
            VALID.replace("aof_enabled:0", "aof_enabled:1"),
            NodeInfo {
                aof_enabled: true,
                ..OBSERVED
            },
        ),
    ];
    for (info, want) in cases {
        assert_eq!(parse_info(&info), Ok(want), "{info:?}");
    }
}

fn unavailable_cases() -> Vec<String> {
    let mut cases: Vec<String> = [
        ("# Memory\r\n", ""),
        ("# Stats\r\n", ""),
        ("# Errorstats\r\n", ""),
        ("# Persistence\r\n", ""),
        ("aof_enabled:0\r\n", ""),
        ("aof_enabled:0", "aof_enabled:unknown"),
        ("used_memory:101\r\n", ""),
        ("used_memory_rss:202\r\n", ""),
        ("maxmemory:303\r\n", ""),
        ("maxmemory_policy:noeviction\r\n", ""),
        ("noeviction", ""),
        ("noeviction", "no eviction"),
        ("evicted_keys:4\r\n", ""),
        ("used_memory:101", "used_memory:101\r\nused_memory:102"),
        ("count=5", "5"),
    ]
    .into_iter()
    .map(|(from, to)| VALID.replace(from, to))
    .collect();
    cases.extend([
        String::new(),
        VALID.replace("used_memory:101\r\n", "") + "used_memory:101\r\n",
        format!("{VALID}# Errorstats\r\n"),
        format!("{VALID}errorstat_OOM:count=6\r\n"),
        format!("{VALID}errorstat_ERRORSTATS_DISABLED:count=1\r\n"),
        format!("{VALID}errorstat_ERR:count=NaN\r\n"),
        format!("{VALID}invalid\r\n"),
        format!("mkd:{VALID}"),
        format!("txt:txt:{VALID}"),
    ]);
    for value in [
        "",
        "-1",
        "+1",
        "1.5",
        "NaN",
        "Inf",
        "18446744073709551616",
        " 1",
        "1 ",
        "١",
    ] {
        cases.push(VALID.replace("used_memory:101", &format!("used_memory:{value}")));
        cases.push(VALID.replace("count=5", &format!("count={value}")));
    }
    cases
}

#[test]
fn rejects_the_unavailable_cases() {
    for info in unavailable_cases() {
        assert_eq!(parse_info(&info), Err(InfoError::Malformed), "{info:?}");
    }
}

#[test]
fn bounds_info_size_and_survives_adversarial_replies() {
    let filler = "x".repeat(MAX_INFO_BYTES - VALID.len() - "# Server\n".len() - "k:\n".len());
    let exact = format!("{VALID}# Server\nk:{filler}\n");
    assert_eq!(exact.len(), MAX_INFO_BYTES);
    assert_eq!(parse_info(&exact), Ok(OBSERVED));
    assert_eq!(parse_info(&format!("{exact} ")), Err(InfoError::Oversized));
    for hostile in [
        "\r".repeat(MAX_INFO_BYTES),
        "\n".repeat(MAX_INFO_BYTES),
        "# \n".repeat(MAX_INFO_BYTES / 3),
        "# Server\n".repeat(MAX_INFO_BYTES / 9),
        ":".repeat(MAX_INFO_BYTES),
        "\0".repeat(MAX_INFO_BYTES),
        "# Memory\nused_memory:".to_owned() + &"9".repeat(MAX_INFO_BYTES - 21),
    ] {
        assert!(hostile.len() <= MAX_INFO_BYTES);
        assert_eq!(parse_info(&hostile), Err(InfoError::Malformed));
    }
}

#[test]
fn endpoint_labels_must_be_bounded_host_ports() {
    for endpoint in ["127.0.0.1:16380", "[::1]:6379", "valkey.internal:6380"] {
        assert!(bounded_endpoint(endpoint), "{endpoint}");
    }
    for endpoint in [
        "valkey", ":6379", "valkey:", "a b:1", "v\"x:1", "v\\x:1", "::1:6379", "ü:1", "",
    ] {
        assert!(!bounded_endpoint(endpoint), "{endpoint:?}");
    }
    let metrics = Metrics::default();
    assert_eq!(
        metrics.observe_valkey_info(VALID, "valkey", Moment::now()),
        Err(InfoError::Endpoint)
    );
    assert!(has_line(
        &render(&metrics),
        "chat_bot_valkey_observation_success 0"
    ));
}

fn at(base: Instant, offset: Duration) -> Moment {
    Moment {
        wall: UNIX_EPOCH + Duration::from_secs(1_700_000_000) + offset,
        monotonic: base + offset,
    }
}

fn assert_valkey(metrics: &Metrics, now: Moment, success: bool, timestamp: &str) {
    let text = render_at(metrics, now);
    let status = if success { "1" } else { "0" };
    for line in [
        format!("chat_bot_valkey_observation_success {status}"),
        format!("chat_bot_valkey_observation_last_success_timestamp_seconds {timestamp}"),
    ] {
        assert!(has_line(&text, &line), "missing {line}:\n{text}");
    }
    for (name, value, kind) in [
        ("memory_used_bytes", "101", "gauge"),
        ("memory_rss_bytes", "202", "gauge"),
        ("memory_limit_bytes", "303", "gauge"),
        (
            "evicted_keys_total{valkey_endpoint=\"127.0.0.1:16380\"}",
            "4",
            "counter",
        ),
        (
            "oom_errors_total{valkey_endpoint=\"127.0.0.1:16380\"}",
            "5",
            "counter",
        ),
        ("noeviction", "1", "gauge"),
        ("aof_enabled", "0", "gauge"),
        (
            "node_info{valkey_endpoint=\"127.0.0.1:16380\"}",
            "1",
            "gauge",
        ),
    ] {
        let family = name.split('{').next().unwrap_or(name);
        let present = has_line(&text, &format!("chat_bot_valkey_{name} {value}"))
            && has_line(&text, &format!("# TYPE chat_bot_valkey_{family} {kind}"));
        assert_eq!(present, success, "{name}:\n{text}");
        if !success {
            assert!(
                !text.contains(&format!("chat_bot_valkey_{family}")),
                "{text}"
            );
        }
    }
}

#[test]
fn freshness_expires_after_32_seconds_and_recovers() {
    let base = Instant::now();
    let metrics = Metrics::default();
    let start = at(base, Duration::ZERO);
    assert_valkey(&metrics, start, false, "0");
    metrics.observe_valkey_unavailable();
    assert_valkey(&metrics, start, false, "0");
    metrics
        .observe_valkey_info(VALID, "127.0.0.1:16380", start)
        .expect("valid");
    assert_valkey(&metrics, start, true, "1700000000");
    assert_valkey(
        &metrics,
        at(base, Duration::from_secs(32)),
        true,
        "1700000000",
    );
    let stale = Duration::from_secs(32) + Duration::from_nanos(1);
    assert_valkey(&metrics, at(base, stale), false, "1700000000");
    metrics.observe_valkey_unavailable();
    assert_valkey(&metrics, start, false, "1700000000");
    let second = at(base, Duration::from_millis(1999));
    metrics
        .observe_valkey_info(VALID, "127.0.0.1:16380", second)
        .expect("valid");
    assert_valkey(&metrics, second, true, "1700000001");
    let later = at(base, Duration::from_secs(2));
    assert_eq!(
        metrics.observe_valkey_info("invalid", "127.0.0.1:16380", later),
        Err(InfoError::Malformed)
    );
    assert_valkey(&metrics, later, false, "1700000001");
}

#[test]
fn freshness_uses_the_monotonic_clock_not_wall_time() {
    let base = Instant::now();
    let metrics = Metrics::default();
    let observed = at(base, Duration::ZERO);
    metrics
        .observe_valkey_info(VALID, "127.0.0.1:16380", observed)
        .expect("valid");
    let wall_jumped = Moment {
        wall: observed.wall + Duration::from_secs(3600),
        monotonic: observed.monotonic + Duration::from_secs(1),
    };
    assert_valkey(&metrics, wall_jumped, true, "1700000000");
    let pre_epoch = Moment {
        wall: SystemTime::UNIX_EPOCH - Duration::from_secs(5),
        monotonic: base,
    };
    let metrics = Metrics::default();
    metrics
        .observe_valkey_info(VALID, "127.0.0.1:16380", pre_epoch)
        .expect("valid");
    assert!(
        render_at(&metrics, pre_epoch)
            .contains("\nchat_bot_valkey_observation_last_success_timestamp_seconds 0\n")
    );
}

#[test]
fn node_change_replaces_counter_identity() {
    let metrics = Metrics::default();
    let now = Moment::now();
    metrics
        .observe_valkey_info(VALID, "127.0.0.1:16380", now)
        .expect("valid");
    metrics
        .observe_valkey_info(
            &VALID.replace("count=5", "count=19"),
            "127.0.0.2:16380",
            now,
        )
        .expect("valid");
    let text = render_at(&metrics, now);
    assert!(!text.contains("127.0.0.1:16380"), "{text}");
    assert!(has_line(
        &text,
        r#"chat_bot_valkey_oom_errors_total{valkey_endpoint="127.0.0.2:16380"} 19"#
    ));
}
