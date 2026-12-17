use std::time::{Duration, SystemTime};

use chatbot_provider::config;

use super::settings;
use crate::inbox::item::remaining_queue_age;
use crate::inbox::shared::Capacity;
use crate::inbox::{Outcome, Settings};
use crate::storage::webhook_inbox::InboxPolicy;

const COMBINE_TABLE: [[&str; 10]; 10] = [
    [
        "success",
        "rejected",
        "stale",
        "panic",
        "shutdown",
        "timeout",
        "canceled",
        "failed",
        "permanent",
        "outcome_unknown",
    ],
    [
        "rejected",
        "rejected",
        "stale",
        "panic",
        "shutdown",
        "timeout",
        "canceled",
        "failed",
        "permanent",
        "outcome_unknown",
    ],
    [
        "stale",
        "stale",
        "stale",
        "stale",
        "stale",
        "stale",
        "stale",
        "stale",
        "stale",
        "outcome_unknown",
    ],
    [
        "panic",
        "panic",
        "stale",
        "panic",
        "panic",
        "panic",
        "panic",
        "panic",
        "permanent",
        "outcome_unknown",
    ],
    [
        "shutdown",
        "shutdown",
        "stale",
        "shutdown",
        "shutdown",
        "shutdown",
        "shutdown",
        "shutdown",
        "permanent",
        "outcome_unknown",
    ],
    [
        "timeout",
        "timeout",
        "stale",
        "timeout",
        "timeout",
        "timeout",
        "timeout",
        "timeout",
        "permanent",
        "outcome_unknown",
    ],
    [
        "canceled",
        "canceled",
        "stale",
        "canceled",
        "canceled",
        "canceled",
        "canceled",
        "canceled",
        "permanent",
        "outcome_unknown",
    ],
    [
        "failed",
        "failed",
        "stale",
        "failed",
        "failed",
        "failed",
        "failed",
        "failed",
        "permanent",
        "outcome_unknown",
    ],
    [
        "permanent",
        "permanent",
        "stale",
        "permanent",
        "permanent",
        "permanent",
        "permanent",
        "permanent",
        "permanent",
        "outcome_unknown",
    ],
    [
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
        "outcome_unknown",
    ],
];

const RETRY_DELAYS: [(u64, i64, u64); 50] = [
    (1_000_000_000, -5, 1_000_000_000),
    (1_000_000_000, 0, 1_000_000_000),
    (1_000_000_000, 1, 1_000_000_000),
    (1_000_000_000, 2, 2_000_000_000),
    (1_000_000_000, 3, 4_000_000_000),
    (1_000_000_000, 9, 256_000_000_000),
    (1_000_000_000, 10, 256_000_000_000),
    (1_000_000_000, 11, 256_000_000_000),
    (1_000_000_000, 64, 256_000_000_000),
    (1_000_000_000, 100_000, 256_000_000_000),
    (36_028_797_018_963_968, -5, 36_028_797_018_963_968),
    (36_028_797_018_963_968, 0, 36_028_797_018_963_968),
    (36_028_797_018_963_968, 1, 36_028_797_018_963_968),
    (36_028_797_018_963_968, 2, 72_057_594_037_927_936),
    (36_028_797_018_963_968, 3, 144_115_188_075_855_872),
    (36_028_797_018_963_968, 9, 9_223_372_036_854_775_807),
    (36_028_797_018_963_968, 10, 9_223_372_036_854_775_807),
    (36_028_797_018_963_968, 11, 9_223_372_036_854_775_807),
    (36_028_797_018_963_968, 64, 9_223_372_036_854_775_807),
    (36_028_797_018_963_968, 100_000, 9_223_372_036_854_775_807),
    (36_028_797_018_963_969, -5, 36_028_797_018_963_969),
    (36_028_797_018_963_969, 0, 36_028_797_018_963_969),
    (36_028_797_018_963_969, 1, 36_028_797_018_963_969),
    (36_028_797_018_963_969, 2, 72_057_594_037_927_938),
    (36_028_797_018_963_969, 3, 144_115_188_075_855_876),
    (36_028_797_018_963_969, 9, 9_223_372_036_854_775_807),
    (36_028_797_018_963_969, 10, 9_223_372_036_854_775_807),
    (36_028_797_018_963_969, 11, 9_223_372_036_854_775_807),
    (36_028_797_018_963_969, 64, 9_223_372_036_854_775_807),
    (36_028_797_018_963_969, 100_000, 9_223_372_036_854_775_807),
    (72_057_594_037_927_936, -5, 72_057_594_037_927_936),
    (72_057_594_037_927_936, 0, 72_057_594_037_927_936),
    (72_057_594_037_927_936, 1, 72_057_594_037_927_936),
    (72_057_594_037_927_936, 2, 144_115_188_075_855_872),
    (72_057_594_037_927_936, 3, 288_230_376_151_711_744),
    (72_057_594_037_927_936, 9, 9_223_372_036_854_775_807),
    (72_057_594_037_927_936, 10, 9_223_372_036_854_775_807),
    (72_057_594_037_927_936, 11, 9_223_372_036_854_775_807),
    (72_057_594_037_927_936, 64, 9_223_372_036_854_775_807),
    (72_057_594_037_927_936, 100_000, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, -5, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 0, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 1, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 2, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 3, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 9, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 10, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 11, 9_223_372_036_854_775_807),
    (9_223_372_036_854_775_807, 64, 9_223_372_036_854_775_807),
    (
        9_223_372_036_854_775_807,
        100_000,
        9_223_372_036_854_775_807,
    ),
];

#[test]
fn combine_matches_the_outcome_table() {
    for (row, current) in Outcome::ALL.into_iter().enumerate() {
        for (column, next) in Outcome::ALL.into_iter().enumerate() {
            assert_eq!(
                current.combine(next).as_str(),
                COMBINE_TABLE[row][column],
                "{current:?} then {next:?}"
            );
        }
    }
}

#[test]
fn outcome_labels_are_stable() {
    let labels = Outcome::ALL.map(Outcome::as_str);
    assert_eq!(labels, COMBINE_TABLE[0]);
}

#[test]
fn retry_delay_doubles_from_base_and_caps_at_256x() {
    let retry = Settings {
        retry_base_delay: Duration::from_secs(1),
        ..settings()
    };
    let delays: Vec<u64> = (0..=12)
        .map(|attempts| retry.retry_delay(attempts).as_secs())
        .collect();
    assert_eq!(delays, [1, 1, 2, 4, 8, 16, 32, 64, 128, 256, 256, 256, 256]);
}

#[test]
fn retry_delay_saturates_at_the_overflow_edges() {
    for (base, attempts, want) in RETRY_DELAYS {
        let retry = Settings {
            retry_base_delay: Duration::from_nanos(base),
            ..settings()
        };
        assert_eq!(
            retry.retry_delay(attempts),
            Duration::from_nanos(want),
            "base {base} attempts {attempts}"
        );
    }
}

#[test]
fn settings_reject_unsafe_values_in_field_order() {
    let unsafe_settings = Settings {
        workers: 0,
        finalize_capacity: 0,
        prune_batch_size: 1001,
        prune_max_batches: 0,
        ..settings()
    };
    let error = unsafe_settings
        .validate(super::POLICY)
        .expect_err("unsafe settings");
    assert_eq!(
        error.to_string(),
        "validate webhook inbox runtime config: invalid webhook inbox runtime config: workers must be >= 1\nfinalize capacity must be >= finalize concurrency\nmaintenance batch size must be between 1 and 1000\nmaintenance max batches must be between 1 and 10"
    );
    assert_eq!(settings().validate(super::POLICY), Ok(()));
}

#[test]
fn settings_require_a_lease_beyond_the_attempt_envelope() {
    let policy = InboxPolicy {
        lease: Duration::from_secs(9),
        ..super::POLICY
    };
    let error = settings().validate(policy).expect_err("short lease");
    assert_eq!(
        error.problems(),
        [
            "processing lease must exceed max queue age plus job timeout and twice the cleanup timeout"
        ]
    );
}

#[test]
fn settings_map_from_the_inbox_profile() {
    let profile = config::Inbox {
        workers: 2,
        prefetch_capacity: 3,
        attempt_timeout: Duration::from_secs(4),
        max_queue_age: Duration::from_secs(5),
        cleanup_timeout: Duration::from_secs(6),
        finalize_concurrency: 7,
        finalize_capacity: 8,
        poll_interval: Duration::from_millis(9),
        claim_batch_size: 10,
        processing_lease: Duration::from_secs(11),
        retry_base_delay: Duration::from_secs(12),
        max_attempts: 13,
        terminal_retention: Duration::from_secs(14),
        prune_interval: Duration::from_secs(15),
        prune_batch_size: 16,
        prune_max_batches: 17,
        admit_timeout: Duration::from_secs(18),
        dedup_ttl: Duration::from_secs(19),
        dedup_timeout: Duration::from_secs(20),
        max_body_bytes: 21,
    };
    let expected = Settings {
        workers: 2,
        queue_size: 3,
        job_timeout: Duration::from_secs(4),
        max_queue_age: Duration::from_secs(5),
        cleanup_timeout: Duration::from_secs(6),
        finalize_concurrency: 7,
        finalize_capacity: 8,
        poll_interval: Duration::from_millis(9),
        claim_batch_size: 10,
        retry_base_delay: Duration::from_secs(12),
        max_attempts: 13,
        prune_interval: Duration::from_secs(15),
        prune_batch_size: 16,
        prune_max_batches: 17,
        admit_timeout: Duration::from_secs(18),
    };
    assert_eq!(Settings::from(&profile), expected);
}

#[test]
fn claim_latency_consumes_queue_age() {
    let max = Duration::from_secs(5);
    let now = SystemTime::now();
    assert_eq!(
        remaining_queue_age(max, now - Duration::from_secs(1), now),
        Some(Duration::from_secs(4))
    );
    assert_eq!(remaining_queue_age(max, now - max, now), None);
    assert_eq!(
        remaining_queue_age(max, now - Duration::from_secs(6), now),
        None
    );
    assert_eq!(
        remaining_queue_age(max, now + Duration::from_secs(1), now),
        Some(Duration::from_secs(6))
    );
}

#[test]
fn claim_slots_reserve_finalizer_capacity() {
    let capacity = Capacity::default();
    let limits = settings();
    let cases = [
        (0, 0, 2),
        (1, 1, 1),
        (2, 2, 0),
        (0, 3, 0),
        (0, 2, 1),
        (3, 4, 0),
    ];
    for (queued, reserved, available) in cases {
        capacity
            .queued
            .store(queued, std::sync::atomic::Ordering::SeqCst);
        capacity
            .reserved
            .store(reserved, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            capacity.available(&limits),
            available,
            "{queued}/{reserved}"
        );
    }
}
