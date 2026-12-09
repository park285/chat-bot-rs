use iris_client::webhook::{Admission, MessageAdmitter};

use super::{Fixture, Logs, PATIENCE, Row, body, message, settings};
use crate::inbox::Inbox;
use crate::inbox::supervise::{self, Loop};

async fn admit(inbox: &Inbox, id: &str) -> Result<Admission, String> {
    let request = body(id, id);
    inbox
        .admit_message(&message(&request), &request)
        .await
        .map_err(|error| error.to_string())
}

async fn fail_loop(task: Loop, exit: impl Future<Output = ()> + Send + 'static) -> (Logs, String) {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    let inbox = Inbox {
        shared: fixture.shared(settings()),
    };
    supervise::spawn(&inbox.shared, task, exit);
    tokio::time::timeout(PATIENCE, inbox.failed())
        .await
        .expect("required loop failure was not signalled");
    let failure = rejects_admission(&inbox).await;
    fixture.close().await;
    (logs, failure)
}

async fn rejects_admission(inbox: &Inbox) -> String {
    let failure = inbox.failure().expect("failure recorded");
    assert!(inbox.shared.loops.is_cancelled());
    assert!(!inbox.shared.jobs.is_cancelled());
    let rejected = admit(inbox, "after-failure")
        .await
        .expect_err("admission after failure");
    assert_eq!(
        rejected,
        format!("durable webhook admission unavailable: {failure}")
    );
    assert_eq!(inbox.totals().admissions.rejected, 1);
    failure
}

#[tokio::test]
async fn panicking_consumer_fails_the_runtime() {
    let (logs, failure) = fail_loop(Loop::Consumer, async { panic!("claim failure") }).await;
    assert_eq!(
        failure,
        "required inbox loop exited: webhook_inbox_consumer"
    );
    let recovered = logs.lines("task_panic_recovered");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].field("task"), "webhook_inbox_consumer");
    assert_eq!(recovered[0].field("panic"), "claim failure");
}

#[tokio::test]
async fn panicking_maintenance_fails_the_runtime() {
    let (logs, failure) = fail_loop(Loop::Maintenance, async { panic!("recovery failure") }).await;
    assert_eq!(
        failure,
        "required inbox loop exited: webhook_inbox_maintenance"
    );
    assert_eq!(
        logs.lines("task_panic_recovered")[0].field("panic"),
        "recovery failure"
    );
}

#[tokio::test]
async fn returning_required_loop_fails_without_a_panic_log() {
    let (logs, failure) = fail_loop(Loop::Maintenance, async {}).await;
    assert_eq!(
        failure,
        "required inbox loop exited: webhook_inbox_maintenance"
    );
    assert_eq!(logs.count("task_panic_recovered"), 0);
}

#[tokio::test]
async fn sampler_panic_preserves_admission_and_consumer() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    let (handler, mut jobs) = super::recorder();
    let running = fixture.start(handler, settings());
    supervise::spawn(&running.inbox.shared, Loop::Sampler, async {
        panic!("queue sampler failure")
    });
    let inbox = running.inbox.clone();
    super::wait_until("sampler panic log", || {
        logs.count("task_panic_recovered") == 1
    })
    .await;
    assert_eq!(admit(&inbox, "sampled").await, Ok(Admission::Accepted));
    assert_eq!(super::next(&mut jobs).await.message_id, "message:sampled");
    assert_eq!(inbox.failure(), None);
    assert!(!inbox.shared.loops.is_cancelled());
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn loop_failure_keeps_running_handlers_until_they_settle() {
    let fixture = Fixture::open().await;
    fixture.admit("survivor", "survivor").await;
    let (handler, mut starts) = super::gated();
    let running = fixture.start(handler, settings());
    let (_job, release) = super::next(&mut starts).await;
    supervise::spawn(&running.inbox.shared, Loop::Consumer, async {});
    tokio::time::timeout(PATIENCE, running.inbox.failed())
        .await
        .expect("failure signalled");
    assert!(!running.inbox.shared.jobs.is_cancelled());
    assert_eq!(fixture.row("survivor").await.status, "processing");
    release
        .send(())
        .expect("handler still running after the loop failure");
    fixture.settled("survivor", &Row::completed()).await;
    running.close().await;
    assert_eq!(running.inbox.totals().attempts.success, 1);
    fixture.close().await;
}

#[tokio::test]
async fn close_after_a_loop_failure_still_drains() {
    let fixture = Fixture::open().await;
    let (handler, _jobs) = super::recorder();
    let running = fixture.start(handler, settings());
    supervise::spawn(&running.inbox.shared, Loop::Consumer, async {});
    tokio::time::timeout(PATIENCE, running.inbox.failed())
        .await
        .expect("failure signalled");
    running.close().await;
    fixture.close().await;
}
