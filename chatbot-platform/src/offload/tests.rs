use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::task::JoinSet;

use super::{Canceled, Offload, resolve_join};

static BOUNDED: Offload = Offload::new(16, 2);
static SHARED: Offload = Offload::new(0, 2);
static FAILING: Offload = Offload::new(0, 2);
static CONTENDED: Offload = Offload::new(0, 1);

#[test]
fn only_inputs_above_the_inline_size_leave_the_runtime() {
    assert!(BOUNDED.fits_inline(16));
    assert!(!BOUNDED.fits_inline(17));
}

#[tokio::test]
async fn work_past_the_permit_bound_waits_until_a_permit_returns() {
    let held = BOUNDED
        .permits
        .acquire_many(2)
        .await
        .expect("hold every permit");
    let started = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&started);
    let mut waiting = Box::pin(BOUNDED.try_run(move || counted.fetch_add(1, Ordering::SeqCst) + 1));
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("work ran while every permit was held"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(started.load(Ordering::SeqCst), 0);
    drop(held);
    assert_eq!(waiting.await, Ok(1));
    assert_eq!(BOUNDED.permits.available_permits(), 2);
}

#[tokio::test]
async fn concurrent_work_never_exceeds_the_permit_bound() {
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let mut tasks = JoinSet::new();
    for _ in 0..12 {
        let running = Arc::clone(&running);
        let peak = Arc::clone(&peak);
        tasks.spawn(SHARED.try_run(move || {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(5));
            running.fetch_sub(1, Ordering::SeqCst);
        }));
    }
    while let Some(task) = tasks.join_next().await {
        assert_eq!(task.expect("offloaded work"), Ok(()));
    }
    assert!(peak.load(Ordering::SeqCst) <= 2);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn a_permit_held_by_another_runtime_keeps_a_paused_clock_still() {
    let (entered, held) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("second runtime")
            .block_on(CONTENDED.try_run(move || {
                entered.send(()).expect("announce the held permit");
                std::thread::sleep(Duration::from_millis(100));
            }))
    });
    held.recv().expect("the permit is held");
    let waited = tokio::time::timeout(Duration::from_secs(1), CONTENDED.try_run(|| ())).await;
    assert_eq!(waited, Ok(Ok(())));
    assert_eq!(holder.join().expect("holder thread"), Ok(()));
}

#[tokio::test]
async fn a_panic_in_offloaded_work_reaches_the_caller_once() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let caller = tokio::spawn(FAILING.try_run(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        panic!("offloaded work failed");
    }));
    assert!(caller.await.expect_err("panic propagates").is_panic());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_canceled_join_error_returns_canceled_without_panicking() {
    let handle = tokio::spawn(std::future::pending::<()>());
    handle.abort();
    assert_eq!(resolve_join(handle.await), Err(Canceled));
}
