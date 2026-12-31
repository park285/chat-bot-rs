use std::assert_matches;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chatbot_observability::analytics;
use tokio::time::Instant;
use workercontract::{AttemptTotals, WorkerTotals};

use super::finalize::available_at;
use super::{
    Fixture, PATIENCE, Row, assert_released, gated, next, open_gate, recorder, settings, wait_until,
};
use crate::item::{self, Slot};
use crate::{Settings, TransitionLabel};

#[tokio::test]
async fn closed_gate_returns_both_buffered_lanes_without_backoff() {
    let fixture = Fixture::open().await;
    for id in ["one", "two"] {
        fixture.admit(id, id).await;
    }
    let (handler, mut jobs) = recorder();
    let gate = open_gate();
    let limits = Settings {
        poll_interval: Duration::from_hours(1),
        ..settings()
    };
    let running = fixture.start_when(handler, limits, Arc::clone(&gate));
    let inbox = &running.inbox;
    let held = inbox.shared.workers.acquire().await.unwrap();
    wait_until("both lanes buffered", || {
        inbox.diagnostics().local_buffered_depth == 2 && gate.waiters() == 2
    })
    .await;
    gate.update(None);
    wait_until("both lanes released", || {
        inbox.diagnostics().transition(TransitionLabel::Released) == 2
    })
    .await;
    for id in ["one", "two"] {
        assert_eq!(fixture.row(id).await, Row::pending(0, ""));
    }
    assert_eq!(inbox.shared.capacity.reserved.load(Ordering::Acquire), 0);
    drop(held);
    assert_released(&inbox.shared);
    assert_eq!(inbox.totals(), WorkerTotals::default());
    assert_eq!(
        fixture.observed.outcomes(),
        [] as [Option<analytics::Outcome>; 0]
    );
    assert!(jobs.try_recv().is_err());
    gate.update(Some(Instant::now() + Duration::from_hours(1)));
    inbox.wake_dispatch();
    let mut delivered = [
        next(&mut jobs).await.message_id,
        next(&mut jobs).await.message_id,
    ];
    delivered.sort();
    assert_eq!(delivered, ["message:one", "message:two"]);
    for id in ["one", "two"] {
        fixture.settled(id, &Row::completed()).await;
    }
    running.close().await;
    assert_eq!(inbox.totals().attempts.success, 2);
    fixture.close().await;
}

#[tokio::test]
async fn parent_cancellation_returns_buffered_claim_before_running_handler_finishes() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "a").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(handler, settings());
    let (first, release) = next(&mut starts).await;
    assert_eq!(first.message_id, "message:first");
    fixture.admit("second", "b").await;
    let inbox = &running.inbox;
    wait_until("second partition waiting for the worker", || {
        inbox.shared.dispatch_ready.waiters() == 1
    })
    .await;
    running.parent.cancel();
    wait_until("buffered claim returned", || {
        inbox.diagnostics().transition(TransitionLabel::Released) == 1
    })
    .await;
    assert_eq!(fixture.row("second").await, Row::pending(0, ""));
    assert!(!inbox.shared.jobs.is_cancelled());
    release.send(()).expect("first handler still running");
    fixture.settled("first", &Row::completed()).await;
    running.close().await;
    assert!(starts.try_recv().is_err());
    assert_eq!(inbox.totals().attempts.success, 1);
    assert_eq!(inbox.totals().discarded.shutdown, 1);
    fixture.close().await;
}

#[tokio::test]
async fn failed_predispatch_settlements_only_affect_overlapping_shutdown() {
    for stopping in [false, true] {
        for outcome in [
            Some(crate::Outcome::Rejected),
            Some(crate::Outcome::Stale),
            None,
        ] {
            let fixture = Fixture::open().await;
            fixture.admit("waiting", "a").await;
            let shared = fixture.shared(settings());
            let mut item = fixture.claim_one().await;
            item.claim_token.clear();
            if stopping {
                shared.loops.cancel();
            }
            if let Some(outcome) = outcome {
                shared.finalize(&item, outcome, false).await;
            } else {
                shared.discard_stale(&item).await;
            }
            let deadline = Instant::now() + PATIENCE;
            let released = shared.release_buffered(deadline).await;
            let closed = shared.close(deadline).await;
            if stopping {
                assert_eq!(released, Err(crate::ReleaseError::Settlement));
                assert_eq!(closed, Err(crate::CloseError::Settlement));
            } else {
                released.unwrap();
                closed.unwrap();
            }
            fixture.close().await;
        }
    }
}

#[tokio::test]
async fn cancelled_release_preserves_a_late_refund_failure_on_close() {
    let fixture = Fixture::open().await;
    fixture.admit("waiting", "a").await;
    let (handler, mut jobs) = recorder();
    let running = fixture.start(handler, settings());
    let inbox = &running.inbox;
    let worker = inbox.shared.workers.acquire().await.unwrap();
    let finalizer = inbox.shared.finalizers.acquire().await.unwrap();
    wait_until("buffered claim", || {
        inbox.shared.dispatch_ready.waiters() == 1
    })
    .await;
    {
        let release = inbox.release_buffered(Instant::now() + PATIENCE);
        tokio::select! {
            biased;
            result = release => panic!("refund still blocked: {result:?}"),
            () = std::future::ready(()) => {}
        }
    }
    drop(worker);
    assert_matches!(
        inbox.close(Instant::now()).await,
        Err(crate::CloseError::Deadline { .. })
    );
    fixture
        .backdate("waiting", "lease_until", Duration::from_secs(1))
        .await;
    drop(finalizer);
    for _ in 0..2 {
        assert_eq!(
            inbox.close(Instant::now() + PATIENCE).await,
            Err(crate::CloseError::Settlement)
        );
    }
    assert_eq!(
        inbox.diagnostics().transition(TransitionLabel::ClaimLost),
        1
    );
    assert!(jobs.try_recv().is_err());
    assert_released(&inbox.shared);
    fixture.close().await;
}

#[tokio::test]
async fn forced_shutdown_cannot_confirm_buffered_refunds() {
    let fixture = Fixture::open().await;
    let shared = fixture.shared(settings());
    let held = shared.tasks.token();
    shared
        .close(Instant::now())
        .await
        .expect_err("forced close");
    drop(held);
    assert_eq!(
        shared.release_buffered(Instant::now() + PATIENCE).await,
        Err(crate::ReleaseError::Settlement)
    );
    fixture.close().await;
}

#[tokio::test]
async fn release_deadline_reports_a_blocked_refund_without_aborting_it() {
    let fixture = Fixture::open().await;
    fixture.admit("waiting", "a").await;
    let (handler, mut jobs) = recorder();
    let running = fixture.start(handler, settings());
    let inbox = &running.inbox;
    let worker = inbox.shared.workers.acquire().await.unwrap();
    let finalizer = inbox.shared.finalizers.acquire().await.unwrap();
    wait_until("buffered claim", || {
        inbox.shared.dispatch_ready.waiters() == 1
    })
    .await;
    assert_matches!(
        inbox.release_buffered(Instant::now()).await,
        Err(crate::ReleaseError::Deadline { pending: 1.. }),
    );
    drop(worker);
    drop(finalizer);
    inbox
        .release_buffered(Instant::now() + PATIENCE)
        .await
        .unwrap();
    assert_eq!(fixture.row("waiting").await, Row::pending(0, ""));
    assert!(jobs.try_recv().is_err());
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn closing_dispatch_leaves_the_running_handler_in_charge() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "a").await;
    let (handler, mut starts) = gated();
    let gate = open_gate();
    let running = fixture.start_when(handler, settings(), Arc::clone(&gate));
    let (first, release) = next(&mut starts).await;
    assert_eq!(first.message_id, "message:first");
    fixture.admit("second", "b").await;
    let inbox = &running.inbox;
    wait_until("second lane buffered", || {
        inbox.diagnostics().local_buffered_depth == 1 && gate.waiters() == 1
    })
    .await;
    gate.update(None);
    fixture.settled("second", &Row::pending(0, "")).await;
    assert_eq!(inbox.executor_snapshot().in_flight, 1);
    assert_eq!(fixture.row("first").await.status, "processing");
    release.send(()).expect("first handler still owns its job");
    fixture.settled("first", &Row::completed()).await;
    running.close().await;
    assert!(starts.try_recv().is_err());
    assert_eq!(inbox.diagnostics().transition(TransitionLabel::Released), 1);
    assert_eq!(
        inbox.totals().attempts,
        AttemptTotals {
            success: 1,
            ..AttemptTotals::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn recovery_before_first_poll_revokes_the_claim_even_with_a_free_worker() {
    for expired in [false, true] {
        let fixture = Fixture::open().await;
        fixture.admit("buffered", "lane").await;
        let shared = fixture.shared(settings());
        let gate = &shared.dispatch_ready;
        let generation = gate.ready_generation().unwrap();
        let item = fixture.claim_one().await;
        let slot = Slot::claim(&shared, &item, generation);
        let (handler, mut jobs) = recorder();
        let waiting = item::run(Arc::clone(&shared), Arc::new(handler), item, slot);
        tokio::time::pause();
        if expired {
            gate.update(Some(Instant::now() + Duration::from_secs(1)));
            tokio::time::advance(Duration::from_secs(2)).await;
        } else {
            gate.update(None);
        }
        assert!(gate.update(Some(Instant::now() + Duration::from_mins(1))));
        tokio::time::resume();
        waiting.await;
        assert_eq!(fixture.row("buffered").await, Row::pending(0, ""));
        assert_eq!(shared.totals.snapshot().attempts, AttemptTotals::default());
        assert!(jobs.try_recv().is_err());
        assert_released(&shared);
        fixture.close().await;
    }
}

#[tokio::test]
async fn a_queued_poll_cannot_claim_under_a_reopened_window() {
    let fixture = Fixture::open().await;
    fixture.admit("queued", "lane").await;
    let held = fixture.hold_writer().await;
    let owners_before_claim = Arc::strong_count(&fixture.state.db);
    let (handler, mut jobs) = recorder();
    let gate = open_gate();
    let limits = Settings {
        poll_interval: Duration::from_hours(1),
        ..settings()
    };
    let running = fixture.start_when(handler, limits, Arc::clone(&gate));
    tokio::time::timeout(PATIENCE, gate.checked.notified())
        .await
        .expect("poll");
    wait_until("claim release guard waiting for writer", || {
        Arc::strong_count(&fixture.state.db) > owners_before_claim
    })
    .await;
    gate.update(None);
    gate.update(Some(Instant::now() + PATIENCE));
    held.release().await;
    tokio::time::timeout(PATIENCE, gate.checked.notified())
        .await
        .expect("writer");
    assert_eq!(fixture.row("queued").await, Row::pending(0, ""));
    running.inbox.wake_dispatch();
    assert_eq!(next(&mut jobs).await.message_id, "message:queued");
    fixture.settled("queued", &Row::completed()).await;
    running.close().await;
    assert_eq!(
        running
            .inbox
            .diagnostics()
            .transition(TransitionLabel::Released),
        0
    );
    assert_eq!(running.inbox.totals().attempts.success, 1);
    assert!(jobs.try_recv().is_err());
    fixture.close().await;
}

#[tokio::test]
async fn immediate_recovery_does_not_keep_the_previous_windows_claim() {
    for polled in [false, true] {
        revoke_during_spawn(polled).await;
    }
}

async fn assert_waiting(waiting: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        () = waiting => panic!("worker is occupied"),
        () = std::future::ready(()) => {}
    }
}

async fn due_retry(fixture: &Fixture) -> i64 {
    use chatbot_state::storage::webhook_inbox::{Settlement, Transition};

    fixture.admit("buffered", "lane").await;
    let item = fixture.claim_one().await;
    let now = std::time::SystemTime::now();
    fixture
        .stamp("buffered", "created_at", now - Duration::from_secs(2))
        .await;
    let retry = Settlement::Retry {
        detail: "failed",
        available_at: now - Duration::from_secs(1),
        max_attempts: i64::from(settings().max_attempts),
        terminal: None,
    };
    assert_eq!(
        fixture.repo.settle(&item, retry, None).await.unwrap(),
        Transition::Retry
    );
    available_at(fixture, "buffered").await
}

async fn revoke_during_spawn(polled: bool) {
    let fixture = Fixture::open().await;
    let initial = due_retry(&fixture).await;
    let shared = fixture.shared(settings());
    let generation = shared.dispatch_ready.ready_generation().unwrap();
    let item = fixture.claim_one().await;
    let slot = Slot::claim(&shared, &item, generation);
    let held = shared.workers.acquire().await.unwrap();
    let (handler, mut jobs) = recorder();
    let waiting = item::run(Arc::clone(&shared), Arc::new(handler), item, slot);
    let mut waiting = std::pin::pin!(waiting);
    if polled {
        assert_waiting(&mut waiting).await;
    }
    shared.dispatch_ready.update(None);
    shared
        .dispatch_ready
        .update(Some(Instant::now() + Duration::from_mins(1)));
    tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .expect("failure revokes the buffered claim even after recovery");
    assert_eq!(fixture.row("buffered").await, Row::pending(1, "failed"));
    assert!(jobs.try_recv().is_err());
    assert_eq!(available_at(&fixture, "buffered").await, initial);
    drop(held);
    assert_released(&shared);
    fixture.close().await;
}

#[tokio::test]
async fn renewed_dispatch_expires_during_worker_wait_without_resetting_queue_age() {
    for (renewal, elapsed, expected) in [(6, 7, Row::pending(0, "")), (20, 11, Row::stale(1))] {
        let fixture = Fixture::open().await;
        fixture.admit("waiting", "lane").await;
        let item = fixture.claim_one().await;
        let shared = fixture.shared(settings());
        let generation = shared.dispatch_ready.ready_generation().unwrap();
        let slot = Slot::claim(&shared, &item, generation);
        let held = shared.workers.acquire().await.unwrap();
        let (handler, mut jobs) = recorder();
        tokio::time::pause();
        let start = Instant::now();
        let gate = &shared.dispatch_ready;
        gate.update(Some(start + Duration::from_secs(4)));
        let waiting = item::run(Arc::clone(&shared), Arc::new(handler), item, slot);
        let mut waiting = std::pin::pin!(waiting);
        assert_waiting(&mut waiting).await;
        tokio::time::advance(Duration::from_secs(3)).await;
        gate.update(Some(start + Duration::from_secs(renewal)));
        tokio::time::advance(Duration::from_secs(2)).await;
        tokio::select! {
            biased;
            () = &mut waiting => panic!("renewal keeps the claim live"),
            () = std::future::ready(()) => {}
        }
        assert_eq!(shared.diagnostics().local_buffered_depth, 1);
        tokio::time::advance(Duration::from_secs(elapsed - 5)).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .expect("original queue or renewed dispatch deadline");
        assert_eq!(fixture.row("waiting").await, expected);
        assert!(jobs.try_recv().is_err());
        assert_eq!(shared.capacity.reserved.load(Ordering::Acquire), 0);
        drop(held);
        assert_released(&shared);
        fixture.close().await;
    }
}

#[tokio::test]
async fn closed_dispatch_respects_expired_age_and_replaced_ownership() {
    let fixture = Fixture::open().await;
    let shared = fixture.shared(settings());
    let generation = shared.dispatch_ready.ready_generation().unwrap();
    shared.dispatch_ready.update(None);
    let (handler, mut jobs) = recorder();
    let dispatcher = Arc::new(handler);
    fixture.admit("old", "old").await;
    fixture
        .backdate("old", "created_at", Duration::from_hours(1))
        .await;
    let old = fixture.claim_one().await;
    let slot = Slot::claim(&shared, &old, generation);
    item::run(Arc::clone(&shared), Arc::clone(&dispatcher), old, slot).await;
    assert_eq!(fixture.row("old").await, Row::stale(1));
    fixture.admit("owned", "owned").await;
    let mut stale_owner = fixture.claim_one().await;
    stale_owner.claim_token.clear();
    let slot = Slot::claim(&shared, &stale_owner, generation);
    item::run(Arc::clone(&shared), dispatcher, stale_owner, slot).await;
    assert_eq!(
        shared.diagnostics().transition(TransitionLabel::ClaimLost),
        1
    );
    assert_eq!(
        fixture.row("owned").await,
        Row::terminal("processing", None, 1, "")
    );
    assert_eq!(shared.totals.snapshot().attempts, AttemptTotals::default());
    assert!(jobs.try_recv().is_err());
    assert_released(&shared);
    fixture.close().await;
}
