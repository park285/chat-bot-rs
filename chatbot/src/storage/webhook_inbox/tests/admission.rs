use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use iris_client::REPLY_ADMISSION_RETENTION;
use iris_client::webhook::Message;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use workercontract::AdmissionResult;

use super::{Draws, Fixture, POLICY, body, message, request, unpartitioned};
use crate::platform::errorchain::Chain;
use crate::storage::statedb::{Tx, from_unix_ms};
use crate::storage::webhook_inbox::{
    AdmissionRecorder, AdmissionWrite, Admitted, AfterCommit, BoxError, InboxPolicy, Repository,
    stable_message_id, stable_ordering_key,
};
use crate::tests::support::TempState;

const EMPTY_DIGEST: &str =
    "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const ROOM_DIGEST: &str = "sha256:1f1c5b2fad778434024f1537986346927917f4755a6e7d3fd91f22653b7c3132";
const ROOM_THREAD_DIGEST: &str =
    "sha256:cb67da7320b88e5febbb0a509620fc0d93141c22a32e8ce2cab0f7b7a29ac052";
const PARTITION_DIGEST: &str =
    "sha256:efcc49ca05eb43b71b7d73d2c56f9777518690031070aa212b494b7534fdb081";

#[derive(Default)]
struct Recorder {
    admitted: Mutex<Vec<SystemTime>>,
    committed: Arc<AtomicUsize>,
    fail: bool,
}

impl AdmissionRecorder for Recorder {
    fn prepare_admission(self: Arc<Self>, _message: &Message) -> Option<AdmissionWrite> {
        Some(Box::new(move |_tx: &Tx<'_>, admitted_at: SystemTime| {
            self.admitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(admitted_at);
            if self.fail {
                return Err(BoxError::from("mention capture failed"));
            }
            let committed = Arc::clone(&self.committed);
            Ok(Box::new(move || {
                committed.fetch_add(1, Ordering::SeqCst);
            }) as AfterCommit)
        }))
    }
}

fn user_partition(message: &Message) -> Option<String> {
    let user = message.json.user_id.trim();
    (!user.is_empty()).then(|| format!("{user}\x1fstandard"))
}

#[test]
fn stable_identity_trims_and_requires_a_message_id() {
    let mut message = message(&body(&request("mid-1", "")));
    message.json.message_id = " mid-1 ".to_owned();
    assert_eq!(
        stable_message_id(&message).as_deref(),
        Some("message:mid-1")
    );
    message.json.message_id = " ".to_owned();
    assert_eq!(stable_message_id(&message), None);
    message.room = " room ".to_owned();
    message.json.thread_id = Some(" thread-root ".to_owned());
    assert_eq!(stable_ordering_key(&message), ROOM_THREAD_DIGEST);
    message.room = String::new();
    assert_eq!(stable_ordering_key(&message), EMPTY_DIGEST);
}

#[tokio::test]
async fn admission_is_idempotent_and_keeps_the_body_verbatim() {
    let fixture = Fixture::open().await;
    let request = request("mid-1", "");
    assert_eq!(fixture.admit(&request).await.ok(), Some(Admitted::Accepted));
    assert_eq!(
        fixture.admit(&request).await.ok(),
        Some(Admitted::Duplicate)
    );
    assert_eq!(
        fixture.row("mid-1").await,
        super::Row::pending(0, "", false)
    );
    let payload: String = fixture
        .scalar("SELECT payload FROM iris_webhook_inbox")
        .await;
    assert_eq!(payload.as_bytes(), &body(&request)[..]);
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM chatbot_webhook_inbox_metadata")
            .await,
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn admission_without_body_or_identity_fails_before_writing() {
    let fixture = Fixture::open().await;
    let encoded = body(&request("mid-1", ""));
    let mut anonymous = message(&encoded);
    let empty = fixture
        .repo
        .admit(&anonymous, &Bytes::new(), None)
        .await
        .expect_err("empty body");
    anonymous.json.message_id = " ".to_owned();
    let missing = fixture
        .repo
        .admit(&anonymous, &encoded, None)
        .await
        .expect_err("missing identity");
    assert_eq!(
        (empty.result(), missing.result()),
        (AdmissionResult::Failed, AdmissionResult::Failed)
    );
    assert_eq!(
        Chain(&missing).to_string(),
        "admit webhook inbox message: webhook inbox message has no durable producer identity"
    );
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM iris_webhook_inbox")
            .await,
        0
    );
    fixture.close().await;
}

#[tokio::test]
async fn expired_admission_deadline_writes_nothing() {
    let fixture = Fixture::open().await;
    let encoded = body(&request("late", ""));
    let failed = fixture
        .repo
        .admit(&message(&encoded), &encoded, Some(Instant::now()))
        .await
        .expect_err("deadline already passed");
    assert_eq!(failed.result(), AdmissionResult::Failed);
    assert_eq!(
        Chain(&failed).to_string(),
        "admit webhook inbox message: webhook inbox write deadline expired before commit"
    );
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM iris_webhook_inbox")
            .await,
        0
    );
    fixture.close().await;
}

#[tokio::test]
async fn ordering_key_joins_room_thread_and_partition_digests() {
    let partitioned = Fixture::partitioned(user_partition).await;
    let blank = Fixture::partitioned(|_| Some(" ".to_owned())).await;
    partitioned.admit_in("threaded", "thread-root").await;
    blank.admit_in("plain", "").await;
    let threaded: String = partitioned
        .scalar("SELECT ordering_key FROM iris_webhook_inbox")
        .await;
    let plain: String = blank
        .scalar("SELECT ordering_key FROM iris_webhook_inbox")
        .await;
    assert_eq!(threaded, format!("{ROOM_THREAD_DIGEST}:{PARTITION_DIGEST}"));
    assert_eq!(plain, format!("{ROOM_DIGEST}:{ROOM_DIGEST}"));
    partitioned.close().await;
    blank.close().await;
}

#[tokio::test]
async fn recorder_runs_once_with_the_durable_admission_time() {
    let recorder = Arc::new(Recorder::default());
    let shared = Arc::clone(&recorder);
    let fixture = Fixture::configured(move |repo| repo.with_admission_recorder(shared)).await;
    fixture.admit_in("mid-1", "").await;
    assert_eq!(
        fixture.admit(&request("mid-1", "")).await.ok(),
        Some(Admitted::Duplicate)
    );
    let created = fixture
        .count("SELECT created_at FROM iris_webhook_inbox")
        .await;
    let admitted = recorder
        .admitted
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(admitted, vec![from_unix_ms(created)]);
    assert_eq!(recorder.committed.load(Ordering::SeqCst), 1);
    fixture.close().await;
}

#[tokio::test]
async fn unknown_admission_commit_reports_outcome_unknown_and_redelivery_admits_once() {
    let recorder = Arc::new(Recorder::default());
    let shared = Arc::clone(&recorder);
    let fixture = Fixture::configured(move |repo| repo.with_admission_recorder(shared)).await;
    fixture.fail_commits_after("INSERT").await;
    let failed = fixture
        .admit(&request("mid-1", ""))
        .await
        .expect_err("admission commit must fail");
    assert_eq!(failed.result(), AdmissionResult::OutcomeUnknown);
    let rows = fixture.count("SELECT (SELECT count(*) FROM iris_webhook_inbox) + (SELECT count(*) FROM chatbot_webhook_inbox_metadata)").await;
    assert_eq!((rows, recorder.committed.load(Ordering::SeqCst)), (0, 0));
    fixture.allow_commits().await;
    fixture.admit_in("mid-1", "").await;
    assert_eq!(
        fixture.admit(&request("mid-1", "")).await.ok(),
        Some(Admitted::Duplicate)
    );
    assert_eq!(recorder.committed.load(Ordering::SeqCst), 1);
    fixture.close().await;
}

#[tokio::test]
async fn recorder_failure_rolls_back_the_webhook_row() {
    let recorder = Arc::new(Recorder {
        fail: true,
        ..Recorder::default()
    });
    let shared = Arc::clone(&recorder);
    let fixture = Fixture::configured(move |repo| repo.with_admission_recorder(shared)).await;
    let failed = fixture
        .admit(&request("mid-1", ""))
        .await
        .expect_err("recorder failure");
    assert_eq!(failed.result(), AdmissionResult::Failed);
    assert_eq!(
        Chain(&failed).to_string(),
        "admit webhook inbox message: record webhook inbox admission side effects: mention capture failed"
    );
    let rows = fixture.count("SELECT (SELECT count(*) FROM iris_webhook_inbox) + (SELECT count(*) FROM chatbot_webhook_inbox_metadata)").await;
    assert_eq!((rows, recorder.committed.load(Ordering::SeqCst)), (0, 0));
    fixture.close().await;
}

#[tokio::test]
async fn policy_requires_a_lease_and_retention_beyond_iris_admission() {
    let state = TempState::open().await;
    let draws = Arc::new(Draws::default());
    let open = |lease, terminal_retention| {
        Repository::new(
            Arc::clone(&state.db),
            InboxPolicy {
                lease,
                terminal_retention,
            },
            draws.clone(),
            unpartitioned,
        )
        .map(|repo| repo.policy())
    };
    let lease = POLICY.lease;
    assert!(open(Duration::ZERO, POLICY.terminal_retention).is_err());
    assert!(open(lease, Duration::ZERO).is_err());
    assert!(open(lease, REPLY_ADMISSION_RETENTION).is_err());
    let longer = REPLY_ADMISSION_RETENTION + Duration::from_millis(1);
    assert_eq!(
        open(lease, longer).ok(),
        Some(InboxPolicy {
            lease,
            terminal_retention: longer
        })
    );
    state.close().await;
}
