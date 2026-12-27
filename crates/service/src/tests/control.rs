mod reserve;

use std::collections::VecDeque;
use std::future::{Future, pending, ready};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chatbot_commands::answer::{Runtime as _, Staging};
use chatbot_features::abuse;
use chatbot_features::irisreply::client_request_id;
use chatbot_features::types::{
    ExecutionLane, IncomingMessage, JobOutcome, LockScope, Locker, MessageContext,
};
use chatbot_features::userlock::InMemoryLocker;
use chatbot_inbox::{Outcome, Processing};
use chatbot_mentioninbox::delivery::Disposition;
use chatbot_mentioninbox::{MAX_CLAIM_ITEMS, Policy, StateRepository};
use chatbot_observability::Metrics;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::Content;
use chatbot_state::storage::webhook_inbox::AdmissionRecorder;
use chatbot_state::testsupport::guard;
use chatbot_state::testsupport::logs::Logs;
use iris_client::webhook::{Message, MessageJson, WebhookMention};
use iris_client::{EVENT_TYPE_MEMBER_NICKNAME_UPDATED, ReplyAcceptedResponse};
use sqlitedb::WriteOptions;

use crate::access::{AccessLists, Banned};
use crate::command::{CommandStage, Settlement};
use crate::escalation::{Escalation, Tracker, escalation_key};
use crate::failure::{FailureNotice, ReplyLedger};
use crate::paidwork::{Limiter, Limits, Refusal};
use crate::queuefull::{Notice, QueueFullNotices, Windows, queue_full_notice_key};
use crate::routing::feed_type;
use crate::scope::Attribution;
use crate::userlock::{UserLocks, user_lock_key};

use super::fixture::{Fixture, ROOM, Setup, USER, message};
use super::{Transport, bodies, counter, meta, replies};

#[test]
fn lock_and_escalation_keys_follow_the_stored_formats() {
    assert_eq!(
        user_lock_key(&meta(), LockScope::Ask).as_deref(),
        Some("bot:lock:ask:505:12345")
    );
    let rootless = MessageContext {
        room_id: " ".to_owned(),
        ..meta()
    };
    assert_eq!(
        user_lock_key(&rootless, LockScope::Draw).as_deref(),
        Some("bot:lock:draw:room-root:12345")
    );
    assert_eq!(
        escalation_key(&rootless).as_deref(),
        Some("room-root/12345")
    );
    let anonymous = MessageContext {
        user_id: String::new(),
        ..meta()
    };
    assert_eq!(user_lock_key(&anonymous, LockScope::Ask), None);
    assert_eq!(escalation_key(&anonymous), None);
    assert_eq!(
        queue_full_notice_key("505", "bot.errors.command_queue_full"),
        "chatbot:queue-full-notice:{505}:bot.errors.command_queue_full"
    );
}

fn locks() -> UserLocks<Transport> {
    UserLocks::new(
        InMemoryLocker::new(),
        Arc::new(replies(Transport::default())),
    )
}

#[tokio::test]
async fn second_holder_is_rejected_with_one_notice_until_release() {
    let (logs, _guard) = Logs::capture();
    let locks = locks();
    let ttl = Duration::from_secs(60);
    let held = locks.acquire_lock(&meta(), LockScope::Ask, ttl).await;
    assert!(held.is_some());
    assert!(
        locks
            .acquire_lock(&meta(), LockScope::Ask, ttl)
            .await
            .is_none()
    );
    let other_user = MessageContext {
        user_id: "777".to_owned(),
        ..meta()
    };
    assert!(
        locks
            .acquire_lock(&other_user, LockScope::Ask, ttl)
            .await
            .is_some()
    );
    drop(held);
    assert!(
        locks
            .acquire_lock(&meta(), LockScope::Ask, ttl)
            .await
            .is_some()
    );
    assert_eq!(logs.count("bot_ask_rejected_already_processing"), 1);
    assert_eq!(
        logs.field("bot_ask_rejected_already_processing", "user_id"),
        log_ref("12345")
    );
    logs.assert_absent(&["bot:lock:", "12345"]);
}

#[tokio::test]
async fn lock_held_by_a_dropped_future_is_released() {
    let locks = locks();
    let ttl = Duration::from_secs(60);
    let mut holder = Box::pin(async {
        let _held = locks.acquire_lock(&meta(), LockScope::Ask, ttl).await;
        pending::<()>().await;
    });
    tokio::select! {
        biased;
        () = &mut holder => unreachable!("holder never completes"),
        () = ready(()) => {}
    }
    assert!(
        locks
            .acquire_lock(&meta(), LockScope::Ask, ttl)
            .await
            .is_none()
    );
    drop(holder);
    assert!(
        locks
            .acquire_lock(&meta(), LockScope::Ask, ttl)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn missing_lock_identity_replies_generation_failure() {
    let (logs, _guard) = Logs::capture();
    let locks = locks();
    let anonymous = MessageContext {
        user_id: String::new(),
        ..meta()
    };
    assert!(
        locks
            .acquire_lock(&anonymous, LockScope::Ask, Duration::from_secs(1))
            .await
            .is_none()
    );
    assert_eq!(logs.count("bot_user_lock_key_unavailable"), 1);
}

#[test]
fn command_stage_settles_from_recorded_progress() {
    let stage = CommandStage::default();
    assert_eq!(
        stage.settle(JobOutcome::Timeout),
        Settlement::FailedBeforeWork
    );
    assert_eq!(
        stage.settle(JobOutcome::Panic),
        Settlement::FailedBeforeWork
    );
    assert_eq!(
        stage.settle(JobOutcome::Success),
        Settlement::Settled(Outcome::Success)
    );
    stage.mark_side_effect();
    assert_eq!(
        stage.settle(JobOutcome::Timeout),
        Settlement::Settled(Outcome::Unknown)
    );
    assert_eq!(
        stage.settle(JobOutcome::Panic),
        Settlement::Settled(Outcome::Panic)
    );
    stage.mark_reply_stage();
    stage.mark_side_effect();
    assert_eq!(
        stage.settle(JobOutcome::Timeout),
        Settlement::Settled(Outcome::Timeout)
    );
    stage.report(Outcome::Failed);
    assert_eq!(
        stage.settle(JobOutcome::Success),
        Settlement::Settled(Outcome::Success.combine(Outcome::Failed))
    );
}

struct Ledger(Result<bool, &'static str>);

impl ReplyLedger for Ledger {
    type Error = std::io::Error;

    fn has_reply(
        &self,
        _meta: &MessageContext,
    ) -> impl Future<Output = Result<bool, std::io::Error>> + Send {
        ready(self.0.map_err(std::io::Error::other))
    }
}

async fn finalize(ledger: Result<bool, &'static str>, transport: Transport) -> (Outcome, usize) {
    finalize_after(JobOutcome::Timeout, ledger, transport).await
}

async fn finalize_after(
    outcome: JobOutcome,
    ledger: Result<bool, &'static str>,
    transport: Transport,
) -> (Outcome, usize) {
    let replies = replies(transport);
    let notice = FailureNotice {
        replies: &replies,
        ledger: &Ledger(ledger),
        cleanup: Duration::from_secs(5),
    };
    let outcome = notice.finalize("ask", &meta(), outcome).await;
    (outcome, bodies(&replies).len())
}

#[tokio::test]
async fn panic_before_work_notifies_once_and_otherwise_keeps_retrying() {
    assert_eq!(
        finalize_after(JobOutcome::Panic, Ok(false), Transport::default()).await,
        (Outcome::Permanent, 1)
    );
    assert_eq!(
        finalize_after(JobOutcome::Panic, Ok(false), Transport::failing([true])).await,
        (Outcome::Panic, 1)
    );
    assert_eq!(
        finalize_after(JobOutcome::Panic, Ok(true), Transport::default()).await,
        (Outcome::Panic, 0)
    );
}

#[tokio::test]
async fn timeout_notice_stops_retries_only_after_a_delivered_notice() {
    assert_eq!(
        finalize(Ok(false), Transport::default()).await,
        (Outcome::Permanent, 1)
    );
    assert_eq!(
        finalize(Ok(false), Transport::failing([true])).await,
        (Outcome::Timeout, 1)
    );
    assert_eq!(
        finalize(Ok(true), Transport::default()).await,
        (Outcome::Timeout, 0)
    );
    let (logs, _guard) = Logs::capture();
    assert_eq!(
        finalize(Err("ledger down"), Transport::default()).await,
        (Outcome::Timeout, 0)
    );
    assert_eq!(logs.count("command_timeout_reply_lookup_failed"), 1);
}

#[derive(Default)]
struct FakeWindows {
    reserves: Mutex<VecDeque<Reserved>>,
    released: Mutex<Vec<Released>>,
    stalled_releases: AtomicUsize,
}

type Reserved = Result<bool, std::io::Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Released {
    key: String,
    token: String,
}

impl Windows for Arc<FakeWindows> {
    type Error = std::io::Error;

    fn reserve(
        &self,
        _key: &str,
        _token: &str,
        _ttl: Duration,
    ) -> impl Future<Output = Result<bool, std::io::Error>> + Send {
        let next = self
            .reserves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        ready(next.unwrap_or(Ok(true)))
    }

    fn release(
        &self,
        key: &str,
        token: &str,
    ) -> impl Future<Output = Result<(), std::io::Error>> + Send {
        self.released
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Released {
                key: key.to_owned(),
                token: token.to_owned(),
            });
        let stalled = self
            .stalled_releases
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        async move {
            if stalled {
                pending::<()>().await;
            }
            Ok(())
        }
    }
}

const QUEUE_FULL: Notice = Notice {
    message_key: "bot.errors.command_queue_full",
    failure_log: "send_command_queue_full_failed",
};

fn windows(reserves: impl IntoIterator<Item = Result<bool, std::io::Error>>) -> Arc<FakeWindows> {
    Arc::new(FakeWindows {
        reserves: Mutex::new(reserves.into_iter().collect()),
        released: Mutex::default(),
        stalled_releases: AtomicUsize::new(0),
    })
}

fn released(windows: &FakeWindows) -> Vec<Released> {
    windows
        .released
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[tokio::test]
async fn queue_full_notice_is_suppressed_inside_the_window() {
    let windows = windows([Ok(true), Ok(false)]);
    let notices = QueueFullNotices::new(Arc::clone(&windows));
    let replies = replies(Transport::default());
    notices.notify(&replies, &meta(), QUEUE_FULL).await;
    assert_eq!(bodies(&replies).len(), 1);
    notices.notify(&replies, &meta(), QUEUE_FULL).await;
    assert_eq!(
        bodies(&replies),
        [replies.message("bot.errors.command_queue_full", &[])]
    );
    assert_eq!(released(&windows), Vec::<Released>::new());
}

#[tokio::test]
async fn failed_queue_full_notice_reopens_the_window_and_gate_errors_fail_open() {
    let (logs, _guard) = Logs::capture();
    let windows = windows([Ok(true), Err(std::io::Error::other("valkey down"))]);
    let notices = QueueFullNotices::new(Arc::clone(&windows));
    let replies = replies(Transport::failing([true]));
    notices.notify(&replies, &meta(), QUEUE_FULL).await;
    let released = released(&windows);
    assert_eq!(released.len(), 1);
    assert_eq!(
        released[0].key,
        queue_full_notice_key("505", QUEUE_FULL.message_key)
    );
    assert_eq!(released[0].token.len(), 32);
    notices.notify(&replies, &meta(), QUEUE_FULL).await;
    assert_eq!(bodies(&replies).len(), 2);
    assert_eq!(logs.count("queue_full_notice_gate_failed"), 1);
}

#[tokio::test]
async fn service_close_reports_an_unsettled_queue_notice_and_can_drain_again() {
    let fixture = Fixture::start(Setup::default()).await;
    let notices = &fixture.service.handle.notices;
    let transport = Transport::default();
    let paused = transport.pause_send(1);
    let replies = replies(transport);
    let context = meta();
    let mut notify = Box::pin(notices.notify(&replies, &context, QUEUE_FULL));
    tokio::select! {
        () = &mut notify => panic!("notice finished before the pending send"),
        () = async {
            while replies.sender().transport().script().sent.is_empty() {
                tokio::task::yield_now().await;
            }
        } => {}
        () = tokio::time::sleep(Duration::from_secs(5)) => panic!("notice never started"),
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(100);
    let failures = fixture.service.close(deadline).await;
    assert!(
        failures
            .iter()
            .any(|error| error.lane == "queue-full notice"),
        "{failures:?}"
    );
    drop(notify);
    assert!(paused.is_closed());
    notices.notify(&replies, &context, QUEUE_FULL).await;
    assert_eq!(bodies(&replies).len(), 1);
    fixture.close().await;
}

#[tokio::test]
async fn aborted_queue_full_notice_releases_its_window() {
    let windows = windows([Ok(true)]);
    let notices = QueueFullNotices::new(Arc::clone(&windows));
    let replies = replies(Transport::hanging());
    let context = meta();
    let mut notify = Box::pin(notices.notify(&replies, &context, QUEUE_FULL));
    let stalled = tokio::time::timeout(Duration::from_millis(50), &mut notify).await;
    assert!(stalled.is_err(), "the send must still be pending");
    drop(notify);
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while released(&windows).is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "the window must be released after the abort"
    );
    assert_eq!(
        released(&windows)[0].key,
        queue_full_notice_key("505", QUEUE_FULL.message_key)
    );
}

#[tokio::test]
async fn release_cut_short_by_an_abort_is_sent_again() {
    let windows = windows([Ok(true)]);
    windows.stalled_releases.store(1, Ordering::SeqCst);
    let notices = QueueFullNotices::new(Arc::clone(&windows));
    let replies = replies(Transport::failing([true]));
    let context = meta();
    let mut notify = Box::pin(notices.notify(&replies, &context, QUEUE_FULL));
    let stalled = tokio::time::timeout(Duration::from_millis(50), &mut notify).await;
    assert!(stalled.is_err(), "the first release must still be pending");
    assert_eq!(released(&windows).len(), 1);
    drop(notify);
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while released(&windows).len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(waited.is_ok(), "the abort must send the release again");
    let released = released(&windows);
    assert_eq!(released[0], released[1]);
}

#[tokio::test]
async fn queue_full_notice_leaves_the_reply_request_id_to_the_command() {
    let notices = QueueFullNotices::new(windows([Ok(true)]));
    let replies = replies(Transport::default());
    let context = meta();
    notices.notify(&replies, &context, QUEUE_FULL).await;
    let sent = super::sent(&replies);
    assert_eq!(sent.len(), 1);
    assert_ne!(
        Some(sent[0].request_id.as_str()),
        client_request_id(&context, "reply", 0).as_deref()
    );
}

struct FakeTracker {
    muted: Result<bool, &'static str>,
    recorded: Result<abuse::Outcome, &'static str>,
}

impl Tracker for FakeTracker {
    type Error = std::io::Error;

    fn muted(&self, _key: &str) -> impl Future<Output = Result<bool, std::io::Error>> + Send {
        ready(self.muted.map_err(std::io::Error::other))
    }

    fn record(
        &self,
        _key: &str,
    ) -> impl Future<Output = Result<Option<abuse::Outcome>, std::io::Error>> + Send {
        ready(self.recorded.map(Some).map_err(std::io::Error::other))
    }
}

fn escalation(
    muted: Result<bool, &'static str>,
    recorded: Result<abuse::Outcome, &'static str>,
    metrics: &Arc<Metrics>,
) -> Escalation<FakeTracker> {
    Escalation::new(
        FakeTracker { muted, recorded },
        guard(false, None),
        Arc::clone(metrics),
    )
}

#[tokio::test]
async fn muted_users_are_ignored_and_tracker_failures_fail_open_once_per_stage() {
    let (logs, _guard) = Logs::capture();
    let metrics = Arc::new(Metrics::default());
    let counted = Ok(abuse::Outcome::Counted);
    assert!(
        escalation(Ok(true), counted, &metrics)
            .reject_if_muted(&meta())
            .await
    );
    assert!(
        !escalation(Ok(false), counted, &metrics)
            .reject_if_muted(&meta())
            .await
    );
    let failing = escalation(Err("state down"), Err("state down"), &metrics);
    assert!(!failing.reject_if_muted(&meta()).await);
    failing.record_violation(&meta()).await;
    assert_eq!(
        counter(&metrics, "chat_bot_guard_escalation_fail_open_total"),
        2
    );
    assert_eq!(logs.count("guard_escalation_muted_ignored"), 1);
    escalation(
        Ok(false),
        Ok(abuse::Outcome::Muted(Duration::from_mins(10))),
        &metrics,
    )
    .record_violation(&meta())
    .await;
    assert_eq!(logs.count("guard_escalation_muted"), 1);
    logs.assert_absent(&["12345"]);
}

#[test]
fn banned_users_and_rooms_are_ignored_and_exemptions_apply() {
    let lists = AccessLists::new(&["12345"], &["999"], &["505"], &["42"]);
    assert_eq!(lists.banned(&meta()), Some(Banned::User));
    let banned_room = MessageContext {
        user_id: "7".to_owned(),
        room_id: "999".to_owned(),
        ..meta()
    };
    assert_eq!(lists.banned(&banned_room), Some(Banned::Room));
    let metrics = Metrics::default();
    assert!(lists.reject_if_banned(&metrics, &meta()));
    assert_eq!(counter(&metrics, "chat_bot_bot_ignored_total"), 1);
    assert!(lists.quota_exempt(&meta()));
}

fn nickname_update(id: &str, user: i64) -> IncomingMessage {
    let event = serde_json::json!({
        "type": EVENT_TYPE_MEMBER_NICKNAME_UPDATED,
        "sourceLogId": user,
        "chatId": 505,
        "userId": user,
        "previousDisplayName": "이전닉",
        "currentDisplayName": "현재닉",
        "createdAtMs": 1_778_226_335_000_i64,
    });
    IncomingMessage {
        message_type: EVENT_TYPE_MEMBER_NICKNAME_UPDATED.to_owned(),
        ..message(id, &event.to_string())
    }
}

#[tokio::test]
async fn nickname_updates_are_announced_unless_the_user_is_banned() {
    let fixture = Fixture::start(Setup {
        access: AccessLists::new(&["666"], &["667"], &[ROOM], &["667"]),
        ..Setup::default()
    })
    .await;
    for (id, user, announced) in [("801", 666, 0), ("802", 667, 1)] {
        fixture
            .service
            .handle_incoming(&Processing::default(), nickname_update(id, user))
            .await;
        assert_eq!(fixture.bodies().len(), announced, "{user}");
    }
    assert!(fixture.bodies()[0].contains("현재닉"));
    fixture.close().await;
}

#[tokio::test]
async fn an_unsent_nickname_announcement_is_repeated_when_the_inbox_redelivers_it() {
    let fixture = Fixture::start(Setup::default()).await;
    let mut refused = ReplyAcceptedResponse::default();
    refused.success = true;
    refused.delivery = "failed".to_owned();
    fixture
        .iris
        .0
        .transport
        .script()
        .responses
        .push_back(Ok(refused));
    let update = nickname_update("804", 667);
    for expected in [Outcome::Failed, Outcome::Success] {
        let processing = Processing::default();
        Box::pin(
            Attribution::Message(processing.clone())
                .scope(fixture.service.handle_incoming(&processing, update.clone())),
        )
        .await;
        assert_eq!(processing.settled().await, expected);
    }
    let sent = fixture.iris.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
    fixture.close().await;
}

async fn settle_timeout_after_staging(
    fixture: &Fixture,
    context: &MessageContext,
) -> (bool, Settlement) {
    let stage = CommandStage::default();
    let staging = Staging {
        reply_text: "안내".to_owned(),
        content: Content::Notice,
    };
    let staged = Attribution::Job(stage.clone())
        .scope(fixture.service.handle.stage_reply(context, staging))
        .await;
    (staged.is_ok(), stage.settle(JobOutcome::Timeout))
}

#[tokio::test]
async fn staging_a_reply_advances_the_job_only_with_a_complete_identity() {
    let fixture = Fixture::start(Setup::default()).await;
    assert_eq!(
        settle_timeout_after_staging(&fixture, &meta()).await,
        (true, Settlement::Settled(Outcome::Timeout))
    );
    for blank in [
        MessageContext {
            canonical_message_id: " ".to_owned(),
            ..meta()
        },
        MessageContext {
            user_id: String::new(),
            ..meta()
        },
        MessageContext {
            room_id: " ".to_owned(),
            ..meta()
        },
    ] {
        assert_eq!(
            settle_timeout_after_staging(&fixture, &blank).await,
            (false, Settlement::FailedBeforeWork),
            "{blank:?}"
        );
    }
    fixture.close().await;
}

fn mention_webhook(user: &str, chat_log_id: &str, mentioned: Option<&str>) -> Message {
    Message {
        room: ROOM.to_owned(),
        json: MessageJson {
            user_id: user.to_owned(),
            chat_log_id: chat_log_id.to_owned(),
            mentions: mentioned
                .map(|target| WebhookMention {
                    user_id: target.to_owned(),
                    ..WebhookMention::default()
                })
                .into_iter()
                .collect(),
            ..MessageJson::default()
        },
        ..Message::default()
    }
}

async fn claim_missed_mention(fixture: &Fixture, returned: &IncomingMessage) {
    let db = &fixture.state.db;
    let policy = Policy {
        disabled_room_ids: Vec::new(),
        disabled_user_ids: Vec::new(),
        banned_user_ids: Vec::new(),
        banned_room_ids: Vec::new(),
        recent_window: Duration::from_mins(10),
        retention: Duration::from_hours(24),
        claim_limit: MAX_CLAIM_ITEMS,
    };
    let recorder = StateRepository::new(Arc::clone(db), Arc::clone(&fixture.metrics) as _)
        .admission_recorder(&policy, Arc::clone(&fixture.metrics) as _)
        .map(Arc::new)
        .expect("admission recorder");
    for (webhook, age) in [
        (
            mention_webhook("10", "1001", Some(&returned.user_id)),
            Duration::from_mins(30),
        ),
        (
            mention_webhook(&returned.user_id, &returned.chat_log_id, None),
            Duration::from_mins(1),
        ),
    ] {
        let record = Arc::clone(&recorder)
            .prepare_admission(&webhook)
            .expect("mention inbox enabled");
        db.write(WriteOptions::default(), move |tx| {
            record(tx, SystemTime::now() - age)
        })
        .await
        .expect("record admission")();
    }
}

#[tokio::test]
async fn missed_mentions_are_delivered_unless_the_user_or_room_is_banned() {
    for (banned_users, banned_rooms, delivered) in [
        (vec![USER], vec![], 0),
        (vec![], vec![ROOM], 0),
        (vec![ROOM], vec![USER], 1),
    ] {
        let fixture = Fixture::start(Setup {
            access: AccessLists::new(&banned_users, &banned_rooms, &[ROOM], &[USER]),
            mention_inbox: true,
            ..Setup::default()
        })
        .await;
        let returned = message("803", "안녕");
        claim_missed_mention(&fixture, &returned).await;
        let mentions = fixture
            .service
            .controllers
            .mentions
            .as_ref()
            .expect("mention delivery");
        assert_eq!(
            mentions.handle_return(&returned, None).await,
            Disposition::Continue
        );
        assert_eq!(
            fixture.bodies().len(),
            delivered,
            "users {banned_users:?}, rooms {banned_rooms:?}"
        );
        fixture.close().await;
    }
}

#[test]
fn feed_type_reads_only_strict_objects() {
    assert_eq!(feed_type(r#"{"feedType":3}"#), Some(3));
    assert_eq!(feed_type(r#"{"feedType":3,"feedType":4}"#), None);
    assert_eq!(feed_type("[1]"), None);
    assert_eq!(feed_type("{}"), None);
}

#[tokio::test(start_paused = true)]
async fn contended_paid_work_notifies_the_user_once() {
    let limiter = Limiter::new(Limits {
        wait: Duration::ZERO,
        ..Limits::default()
    });
    let replies = replies(Transport::default());
    let held = limiter
        .admit(&replies, &meta(), ExecutionLane::Standard)
        .await;
    assert!(held.is_ok());
    let refused = limiter
        .admit(&replies, &meta(), ExecutionLane::Standard)
        .await
        .err();
    assert_eq!(refused, Some(Refusal::Contention { notified: true }));
    assert_eq!(
        bodies(&replies),
        [replies.message("bot.errors.already_processing", &[])]
    );
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_already_processing_total"),
        1
    );
}
