use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use chatbot_features::types::{ExecutionLane, ExecutionPartition, MessageContext};

use super::{Limiter, Limits, PaidWorkError, partition_for};

fn partition(user: &str, room: &str) -> ExecutionPartition {
    ExecutionPartition::resolve(user, room, "", ExecutionLane::Standard)
}

fn limiter(max_waiters: usize, wait: Duration, max_partitions: usize) -> Limiter {
    Limiter::new(Limits {
        max_waiters,
        wait,
        max_partitions,
    })
}

async fn poll_once<F: Future + Unpin>(future: &mut F) -> Option<F::Output> {
    poll_fn(|context| match Pin::new(&mut *future).poll(context) {
        Poll::Ready(value) => Poll::Ready(Some(value)),
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn dropped_work_releases_its_slot_exactly_once() {
    let limiter = limiter(1, Duration::ZERO, 16);
    let key = partition("a", "505");
    let held = limiter.acquire(&key).await.expect("first holder");
    assert_eq!(limiter.partitions(), 1);
    drop(held);
    assert_eq!(limiter.partitions(), 0);
    let again = limiter.acquire(&key).await.expect("slot released");
    assert_eq!(
        limiter.acquire(&key).await.err(),
        Some(PaidWorkError::WaitTimeout)
    );
    drop(again);
    assert_eq!(limiter.partitions(), 0);
}

#[tokio::test(start_paused = true)]
async fn waiter_dropped_at_its_await_frees_the_queue() {
    let limiter = limiter(1, Duration::from_secs(2), 16);
    let key = partition("a", "505");
    let held = limiter.acquire(&key).await.expect("holder");
    let mut waiter = Box::pin(limiter.acquire(&key));
    assert!(poll_once(&mut waiter).await.is_none());
    assert_eq!(
        limiter.acquire(&key).await.err(),
        Some(PaidWorkError::QueueFull)
    );
    drop(waiter);
    let mut next = Box::pin(limiter.acquire(&key));
    assert!(poll_once(&mut next).await.is_none());
    drop(held);
    assert!(next.await.is_ok());
    assert_eq!(limiter.partitions(), 0);
}

#[tokio::test(start_paused = true)]
async fn waiting_stops_at_the_deadline() {
    let limiter = limiter(1, Duration::from_secs(2), 16);
    let key = partition("a", "505");
    let held = limiter.acquire(&key).await.expect("holder");
    let started = tokio::time::Instant::now();
    assert_eq!(
        limiter.acquire(&key).await.err(),
        Some(PaidWorkError::WaitTimeout)
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    drop(held);
    assert_eq!(limiter.partitions(), 0);
}

#[tokio::test(start_paused = true)]
async fn waiters_are_served_in_arrival_order() {
    let limiter = limiter(3, Duration::from_secs(10), 16);
    let key = partition("a", "505");
    let held = limiter.acquire(&key).await.expect("holder");
    let mut first = Box::pin(limiter.acquire(&key));
    let mut second = Box::pin(limiter.acquire(&key));
    let mut third = Box::pin(limiter.acquire(&key));
    assert!(poll_once(&mut first).await.is_none());
    assert!(poll_once(&mut second).await.is_none());
    assert!(poll_once(&mut third).await.is_none());
    drop(held);
    assert!(poll_once(&mut third).await.is_none());
    assert!(poll_once(&mut second).await.is_none());
    let served = poll_once(&mut first)
        .await
        .expect("first is served")
        .expect("work");
    drop(served);
    assert!(poll_once(&mut third).await.is_none());
    assert!(
        poll_once(&mut second)
            .await
            .expect("second is served")
            .is_ok()
    );
}

#[tokio::test(start_paused = true)]
async fn distinct_users_cannot_grow_the_table_past_its_bound() {
    let limiter = limiter(1, Duration::from_secs(1), 64);
    let mut held = Vec::new();
    for user in 0..64 {
        held.push(
            limiter
                .acquire(&partition(&user.to_string(), "505"))
                .await
                .expect("free slot"),
        );
    }
    assert_eq!(
        limiter.acquire(&partition("overflow", "505")).await.err(),
        Some(PaidWorkError::Saturated)
    );
    drop(held);
    assert_eq!(limiter.partitions(), 0);
    for user in 0..20_000 {
        let work = limiter
            .acquire(&partition(&format!("visitor-{user}"), "505"))
            .await;
        assert!(work.is_ok());
        assert!(limiter.partitions() <= 1);
    }
    assert_eq!(limiter.partitions(), 0);
}

#[tokio::test(start_paused = true)]
async fn same_user_is_serialized_across_rooms_but_not_across_lanes() {
    let limiter = limiter(1, Duration::ZERO, 16);
    let held = limiter
        .acquire(&partition("a", "room-1"))
        .await
        .expect("holder");
    assert_eq!(
        limiter.acquire(&partition("a", "room-2")).await.err(),
        Some(PaidWorkError::WaitTimeout)
    );
    let draw = ExecutionPartition::resolve("a", "room-2", "", ExecutionLane::Draw);
    assert!(limiter.acquire(&draw).await.is_ok());
    drop(held);
}

#[test]
fn propagated_partition_must_match_the_requested_lane() {
    let meta = MessageContext {
        user_id: "a".to_owned(),
        room_id: "505".to_owned(),
        execution_partition: Some(partition("a", "505")),
        ..MessageContext::default()
    };
    assert_eq!(
        partition_for(&meta, ExecutionLane::Draw).err(),
        Some(PaidWorkError::LaneMismatch {
            resolved: ExecutionLane::Standard,
            requested: ExecutionLane::Draw,
        })
    );
    let derived = MessageContext {
        execution_partition: None,
        ..meta
    };
    assert_eq!(
        partition_for(&derived, ExecutionLane::Draw).map(|partition| partition.lane()),
        Ok(ExecutionLane::Draw)
    );
}

#[tokio::test(start_paused = true)]
async fn waiter_dropped_after_the_holder_releases_leaves_no_entry() {
    let limiter = limiter(1, Duration::from_secs(2), 16);
    let key = partition("a", "505");
    let held = limiter.acquire(&key).await.expect("holder");
    let mut waiter = Box::pin(limiter.acquire(&key));
    assert!(poll_once(&mut waiter).await.is_none());
    drop(held);
    drop(waiter);
    assert_eq!(limiter.partitions(), 0);
    assert!(limiter.acquire(&key).await.is_ok());
}
