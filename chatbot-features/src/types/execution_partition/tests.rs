use std::collections::HashSet;

use super::{ExecutionLane, ExecutionPartition};

#[test]
fn identified_partition_encodes_trimmed_identity_and_lane() {
    let standard =
        ExecutionPartition::resolve(" user-1 ", "room", "thread", ExecutionLane::Standard);
    let draw = ExecutionPartition::resolve("user-1", "room", "thread", ExecutionLane::Draw);

    assert_eq!(standard.ordering_partition_key(), "user-1\u{1f}standard");
    assert_eq!(draw.ordering_partition_key(), "user-1\u{1f}draw");
    assert_eq!(
        standard.paid_work_key().to_string(),
        standard.ordering_partition_key()
    );
    assert_eq!(standard.identity(), Some("user-1"));
    assert_eq!(standard.lane(), ExecutionLane::Standard);
    assert!(!standard.is_fallback());
    assert_ne!(standard.paid_work_key(), draw.paid_work_key());
}

#[test]
fn identity_less_partition_falls_back_to_trimmed_room_and_thread() {
    let fallback = ExecutionPartition::resolve("", " room ", " thread ", ExecutionLane::Draw);

    assert_eq!(
        fallback.ordering_partition_key(),
        "room-thread\u{1f}room\u{1f}thread"
    );
    assert_eq!(
        fallback.paid_work_key().to_string(),
        fallback.ordering_partition_key()
    );
    assert!(fallback.is_fallback());
    assert_eq!(fallback.identity(), None);
    assert_eq!(fallback.lane(), ExecutionLane::Draw);
}

#[test]
fn whitespace_only_identity_uses_the_fallback() {
    let fallback =
        ExecutionPartition::resolve(" \u{3000}\u{a0}", "room", "thread", ExecutionLane::Standard);

    assert!(fallback.is_fallback());
    assert_eq!(
        fallback.ordering_partition_key(),
        "room-thread\u{1f}room\u{1f}thread"
    );
}

#[test]
fn fallback_paid_work_key_is_lane_independent() {
    let standard = ExecutionPartition::resolve("", "room", "thread", ExecutionLane::Standard);
    let draw = ExecutionPartition::resolve("", "room", "thread", ExecutionLane::Draw);

    assert_eq!(standard.paid_work_key(), draw.paid_work_key());
    assert_eq!(
        standard.ordering_partition_key(),
        draw.ordering_partition_key()
    );
    assert_ne!(standard.lane(), draw.lane());
    assert_eq!(
        HashSet::from([standard.paid_work_key(), draw.paid_work_key()]).len(),
        1
    );
}

#[test]
fn fallback_drops_thread_without_a_room() {
    let thread_a = ExecutionPartition::resolve("", "", "thread-a", ExecutionLane::Standard);
    let thread_b = ExecutionPartition::resolve("", " ", "thread-b", ExecutionLane::Draw);
    let blank_thread = ExecutionPartition::resolve("", "room", " \t", ExecutionLane::Standard);

    assert_eq!(thread_a.paid_work_key(), thread_b.paid_work_key());
    assert_eq!(thread_a.ordering_partition_key(), "room-thread\u{1f}");
    assert_eq!(
        blank_thread.ordering_partition_key(),
        "room-thread\u{1f}room"
    );
}
