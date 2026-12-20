use std::time::Duration;

use chatbot_inbox::Settings;
use chatbot_provider::config;

use super::super::settings::inbox_settings;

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
    assert_eq!(inbox_settings(&profile), expected);
}
