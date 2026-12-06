use std::collections::BTreeMap;
use std::time::Duration;

use iris_client::webhook::{Metrics as _, SignatureVersionDiagnostics};

use super::{assert_lines, render};
use crate::ai::TokenUsage;
use crate::ai::attempt::{Attempt, Ended, Label, Observer as _};
use crate::bot::mentioninbox::{AdmissionMetrics, PolicyPhase, PolicyScope};
use crate::inbox::{Diagnostics, TransitionLabel};
use crate::platform::analytics::Provider;
use crate::platform::observability::family::{Key, canonical_key};
use crate::platform::observability::labels::{
    ArtifactFormat, ArtifactStatus, CacheHit, GuardDecision, GuardSource,
};
use crate::platform::observability::text;
use crate::platform::observability::{Metrics, Moment, Scrape, WebhookObserver};
use crate::storage::webhook_inbox::DeadReason;

const INFO: &str = "# Memory\r\nused_memory:1\r\nused_memory_rss:2\r\nmaxmemory:3\r\nmaxmemory_policy:noeviction\r\n# Stats\r\nevicted_keys:4\r\n# Persistence\r\naof_enabled:0\r\n# Errorstats\r\nerrorstat_OOM:count=5\r\n";

fn busy() -> std::sync::Arc<Metrics> {
    let metrics = std::sync::Arc::new(Metrics::default());
    let observer = WebhookObserver(std::sync::Arc::clone(&metrics));
    observer.observe_request();
    observer.observe_handler_duration(Duration::from_millis(40));
    metrics.observe_llm_generation(Duration::from_secs(1), &TokenUsage::default());
    metrics.observe_mention_inbox_policy_block(PolicyPhase::Delivery, PolicyScope::Room, 1);
    metrics.observe_artifact_delivery(ArtifactFormat::Csv, ArtifactStatus::Conflict);
    metrics.observe(&Attempt {
        label: Label {
            provider: Provider::Vertex,
            operation: "answer",
        },
        number: 1,
        ended: Ended::Succeeded,
        hedge: false,
        status: Some(200),
        headers: Some(Duration::from_millis(80)),
        first_event: Some(Duration::from_millis(300)),
        total: Duration::from_secs(2),
    });
    metrics
        .observe_valkey_info(INFO, "127.0.0.1:6379", Moment::now())
        .expect("valid INFO");
    metrics
}

fn diagnostics() -> Diagnostics {
    Diagnostics {
        transitions: std::array::from_fn(|index| (TransitionLabel::ALL[index], 1)),
        dead_reasons: [
            (DeadReason::Permanent, 1),
            (DeadReason::MaxAttempts, 0),
            (DeadReason::DecodeFailure, 0),
            (DeadReason::OutcomeUnknown, 0),
        ],
        dead_rows: 1,
        unresolved_dead_rows: 1,
        oldest_retry_age: Duration::ZERO,
        oldest_dead_age: Duration::from_secs(3),
        local_buffered_depth: 0,
        oldest_local_buffered_age: Duration::ZERO,
    }
}

fn family_of<'a>(sample: &'a str, families: &BTreeMap<&str, &str>) -> Option<&'a str> {
    let name = sample.split([' ', '{']).next()?;
    if families.contains_key(name) {
        return Some(name);
    }
    ["_bucket", "_sum", "_count"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .filter(|base| families.get(base) == Some(&"histogram"))
}

fn type_lines(text: &str) -> BTreeMap<&str, &str> {
    let mut families = BTreeMap::new();
    for kind in text.lines().filter_map(|line| line.strip_prefix("# TYPE ")) {
        let (name, kind) = kind.split_once(' ').expect("type kind");
        assert!(
            families.insert(name, kind).is_none(),
            "repeated TYPE {name}"
        );
    }
    families
}

fn help_names(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("# HELP "))
        .map(|help| help.split(' ').next().expect("help name"))
        .collect()
}

fn assert_samples_follow_their_type(text: &str, families: &BTreeMap<&str, &str>) {
    let mut current = "";
    for line in text.lines() {
        if let Some(kind) = line.strip_prefix("# TYPE ") {
            current = kind.split(' ').next().expect("type name");
        } else if !line.starts_with("# HELP ") {
            assert_eq!(
                family_of(line, families),
                Some(current),
                "sample {line:?} outside its family"
            );
        }
    }
}

#[test]
fn every_family_has_one_header_pair_and_contiguous_samples() {
    let metrics = busy();
    let inbox = diagnostics();
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: Some(&inbox),
        workers: None,
        at: Moment::now(),
    };
    let text = String::from_utf8(metrics.render(&scrape)).expect("UTF-8");
    let families = type_lines(&text);
    let helps = help_names(&text);
    assert_eq!(helps.len(), families.len());
    assert!(helps.iter().all(|name| families.contains_key(name)));
    assert_samples_follow_their_type(&text, &families);
    for name in [
        "chat_bot_valkey_node_info",
        "chat_bot_worker_inbox_dead_total",
        "process_resident_memory_bytes",
        "chat_bot_llm_attempts_total",
        "iris_stack_logging_stdout_dropped_total",
        "iris_stack_logging_stdout_truncated_total",
        "iris_stack_logging_file_write_failed_total",
        "iris_stack_logging_file_dropped_total",
    ] {
        assert!(families.contains_key(name), "{name} missing");
    }
    assert!(!families.keys().any(|name| name.starts_with("go_")));
}

#[test]
fn histogram_bucket_edges_are_inclusive_and_cumulative() {
    let metrics = std::sync::Arc::new(Metrics::default());
    let observer = WebhookObserver(std::sync::Arc::clone(&metrics));
    for elapsed in [
        Duration::from_millis(5),
        Duration::from_millis(5) + Duration::from_nanos(1),
        Duration::from_secs(120),
        Duration::from_secs(120) + Duration::from_nanos(1),
    ] {
        observer.observe_handler_duration(elapsed);
    }
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_webhook_handler_duration_seconds_bucket{le="0.005"} 1"#,
            r#"chat_bot_webhook_handler_duration_seconds_bucket{le="0.01"} 2"#,
            r#"chat_bot_webhook_handler_duration_seconds_bucket{le="120"} 3"#,
            r#"chat_bot_webhook_handler_duration_seconds_bucket{le="+Inf"} 4"#,
            "chat_bot_webhook_handler_duration_seconds_count 4",
        ],
    );
    let buckets: Vec<u64> = text
        .lines()
        .filter(|line| line.starts_with("chat_bot_webhook_handler_duration_seconds_bucket"))
        .map(|line| {
            line.rsplit(' ')
                .next()
                .and_then(|v| v.parse().ok())
                .expect("count")
        })
        .collect();
    assert!(
        buckets.windows(2).all(|pair| pair[0] <= pair[1]),
        "{buckets:?}"
    );
}

#[test]
fn closed_label_keys_round_trip_every_combination() {
    type GuardKey = (GuardSource, GuardDecision, CacheHit);
    let combinations = GuardSource::ALL.iter().flat_map(|source| {
        GuardDecision::ALL
            .iter()
            .flat_map(move |decision| [false, true].map(|hit| (*source, *decision, CacheHit(hit))))
    });
    let mut seen = std::collections::BTreeSet::new();
    for key in combinations {
        let (source, decision, CacheHit(hit)) = key;
        let pairs = <GuardKey as Key>::pairs(key.index());
        let expected = [
            ("source", source.as_str()),
            ("decision", decision.as_str()),
            ("cache_hit", if hit { "true" } else { "false" }),
        ];
        assert_eq!(pairs, expected);
        assert!(seen.insert(key.index()));
    }
    assert_eq!(seen.len(), <GuardKey as Key>::COUNT);
    assert_eq!(seen.last().copied(), Some(<GuardKey as Key>::COUNT - 1));
}

#[test]
fn label_text_escapes_prometheus_specials_and_keys_are_length_prefixed() {
    assert_eq!(
        text::labels(&[("a", "x\"y"), ("b", "back\\slash\nline")]),
        r#"a="x\"y",b="back\\slash\nline""#
    );
    assert_eq!(canonical_key(&[("ab", "c"), ("d", "")]), "2:ab=1:c;1:d=0:;");
}

#[test]
fn maximal_cardinality_is_fixed_by_closed_labels() {
    let metrics = Metrics::default();
    let saturate = |metrics: &Metrics| {
        for format in ArtifactFormat::ALL {
            for status in ArtifactStatus::ALL {
                metrics.observe_artifact_delivery(*format, *status);
            }
        }
        for operation in 0..64 {
            let name: &'static str = Box::leak(format!("op_{operation}").into_boxed_str());
            metrics.observe(&Attempt {
                label: Label {
                    provider: Provider::OpenAi,
                    operation: name,
                },
                number: 1,
                ended: Ended::Failed,
                hedge: true,
                status: None,
                headers: None,
                first_event: Some(Duration::from_secs(1)),
                total: Duration::from_secs(1),
            });
        }
    };
    saturate(&metrics);
    let first = render(&metrics).lines().count();
    saturate(&metrics);
    let text = render(&metrics);
    assert_eq!(text.lines().count(), first);
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("chat_bot_answer_artifact_delivery_total{"))
            .count(),
        ArtifactFormat::ALL.len() * ArtifactStatus::ALL.len()
    );
    assert_lines(
        &text,
        &[
            "chat_bot_llm_attempts_total_dropped_series_total 96",
            "chat_bot_llm_attempt_first_event_seconds_dropped_series_total 96",
        ],
    );
}
