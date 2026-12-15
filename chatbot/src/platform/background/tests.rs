use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::Instant;

use super::Task;

const SECOND: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn repeated_deadlines_keep_the_task_until_it_really_finishes() {
    let (release, wait) = oneshot::channel::<()>();
    let task = Task::start(async move { wait.await.expect("release") });
    for _ in 0..2 {
        assert!(task.join(Instant::now() + SECOND).await.is_err());
        assert!(!task.is_finished());
    }
    release.send(()).expect("worker retained");
    for _ in 0..2 {
        task.join(Instant::now() + SECOND)
            .await
            .expect("join")
            .expect("task");
        assert!(task.is_finished());
    }
}

#[tokio::test(start_paused = true)]
async fn canceling_a_waiter_preserves_late_panics_and_other_waiters_deadlines() {
    let (release, wait) = oneshot::channel::<()>();
    let task = Arc::new(Task::start(async move {
        wait.await.expect("release");
        panic!("late failure");
    }));
    let waiter = Arc::clone(&task);
    let joining = tokio::spawn(async move { waiter.join(Instant::now() + SECOND * 10).await });
    tokio::task::yield_now().await;
    assert!(task.running.try_lock().is_err());
    assert!(task.join(Instant::now() + SECOND).await.is_err());
    joining.abort();
    assert!(joining.await.expect_err("canceled").is_cancelled());
    release.send(()).expect("retained");
    let failure = task
        .join(Instant::now() + SECOND)
        .await
        .expect("join")
        .expect_err("task");
    assert!(failure.is_panic());
    assert!(task.is_finished());
}
