use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use iris_client::webhook::{Admission, MessageAdmitter};
use tokio_util::bytes::Bytes;
use workercontract::AdmissionTotals;

use super::{Fixture, Row, body, message, next, recorder, settings};
use crate::inbox::{Inbox, Settings};

async fn admit(inbox: &Inbox, id: &str) -> Result<Admission, String> {
    let request = body(id, id);
    inbox
        .admit_message(&message(&request), &request)
        .await
        .map_err(|error| Chain(&*error).to_string())
}

#[tokio::test]
async fn duplicate_admission_is_already_admitted() {
    let fixture = Fixture::open().await;
    let (handler, mut jobs) = recorder();
    let running = fixture.start(handler, settings());
    assert_eq!(admit(&running.inbox, "same").await, Ok(Admission::Accepted));
    assert_eq!(
        admit(&running.inbox, "same").await,
        Ok(Admission::AlreadyAdmitted)
    );
    next(&mut jobs).await;
    fixture.settled("same", &Row::completed()).await;
    running.close().await;
    let admissions = running.inbox.totals().admissions;
    let want = AdmissionTotals {
        accepted: 1,
        duplicate: 1,
        ..AdmissionTotals::default()
    };
    assert_eq!(admissions, want);
    fixture.close().await;
}

#[tokio::test]
async fn admission_wakes_the_consumer_before_the_next_poll() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "first").await;
    let (handler, mut jobs) = recorder();
    let idle = Settings {
        poll_interval: Duration::from_hours(1),
        ..settings()
    };
    let running = fixture.start(handler, idle);
    assert_eq!(next(&mut jobs).await.message_id, "message:first");
    fixture.settled("first", &Row::completed()).await;
    assert_eq!(
        admit(&running.inbox, "woken").await,
        Ok(Admission::Accepted)
    );
    assert_eq!(next(&mut jobs).await.message_id, "message:woken");
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn admission_deadline_is_reported_with_its_result() {
    let fixture = Fixture::open().await;
    let (handler, _jobs) = recorder();
    let hurried = Settings {
        admit_timeout: Duration::from_millis(30),
        ..settings()
    };
    let running = fixture.start(handler, hurried);
    let held = fixture.hold_writer().await;
    let error = admit(&running.inbox, "late")
        .await
        .expect_err("admission deadline");
    assert!(
        error.starts_with("durable webhook admission: admit webhook inbox message: "),
        "{error}"
    );
    held.release().await;
    running.close().await;
    let admissions = running.inbox.totals().admissions;
    let want = AdmissionTotals {
        failed: 1,
        ..AdmissionTotals::default()
    };
    assert_eq!(admissions, want);
    fixture.close().await;
}

#[tokio::test]
async fn store_rejection_is_counted_as_rejected() {
    let fixture = Fixture::open().await;
    let (handler, _jobs) = recorder();
    let running = fixture.start(handler, settings());
    let request = message(&body("binary", "binary"));
    let error = running
        .inbox
        .admit_message(&request, &Bytes::from_static(b"\xff\xfe"))
        .await
        .expect_err("non UTF-8 body");
    assert_eq!(
        Chain(&*error).to_string(),
        "durable webhook admission: admit webhook inbox message: webhook inbox message body is not UTF-8"
    );
    running.close().await;
    let want = AdmissionTotals {
        rejected: 1,
        ..AdmissionTotals::default()
    };
    assert_eq!(running.inbox.totals().admissions, want);
    fixture.close().await;
}
