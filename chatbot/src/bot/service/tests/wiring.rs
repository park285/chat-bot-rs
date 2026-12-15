use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio_util::task::TaskTracker;

use crate::bot::question::{self, Draft, Replies, Timeouts};
use crate::bot::service::command::CommandStage;
use crate::bot::service::dispatch::{DIRECT_CHAT_ONLY_REPLY, context_id_reply};
use crate::bot::service::images::parse_off_runtime;
use crate::bot::service::lane::{Lane, LaneSettings};
use crate::bot::service::paidwork::{Limiter, Limits, Refusal};
use crate::bot::service::referenced::{MAX_ATTACHMENT_BYTES, ReferencedReply};
use crate::bot::service::runtime::{
    ErrorReply, QuestionSettlement, admit_reported, refusal_outcome, settle_detached,
};
use crate::bot::service::scope::Attribution;
use crate::bot::service::split::split_reply_text;
use crate::bot::service::staged::{Outgoing, split_off_runtime};
use crate::bot::types::{
    ChildJob, ExecutionLane, ExecutionPartition, IncomingMessage, MessageContext,
};
use crate::bot::usage::{self, Content, ReplyState, Repository};
use crate::inbox::{Outcome, Processing};
use crate::platform::observability::Event;
use crate::platform::observability::labels::ThreadBindingCode;
use crate::session::SessionError;
use crate::tests::support::TempState;
use crate::tests::support::logs::Logs;

fn meta(id: &str) -> MessageContext {
    MessageContext {
        canonical_message_id: id.to_owned(),
        user_id: "user-1".to_owned(),
        room_id: "room-1".to_owned(),
        ..MessageContext::default()
    }
}

async fn staged_notice(state: &TempState, id: &str) -> (Replies, Repository) {
    let repository = Repository::new(Arc::clone(&state.db));
    let timeouts = Timeouts {
        lookup: Duration::from_secs(5),
        write: Duration::from_secs(5),
    };
    let questions = Replies::new(repository.clone(), timeouts);
    let draft = Draft {
        rich_text: false,
        reply_text: "안내".to_owned(),
        content: Content::Notice,
    };
    questions
        .stage_reply(&meta(id), draft, None)
        .await
        .expect("stage notice");
    (questions, repository)
}

#[tokio::test]
async fn delivered_question_settles_after_the_job_is_dropped_at_the_settle_point() {
    let state = TempState::open().await;
    let (questions, repository) = staged_notice(&state, "drop-1").await;
    let stored = repository
        .load_reply("drop-1")
        .await
        .expect("load")
        .expect("row");
    let replies = super::replies(super::Transport::default());
    let tracker = TaskTracker::new();
    let context = meta("drop-1");
    let release = state.hold_writer().await;
    let mut job = Box::pin(Attribution::Job(CommandStage::default()).scope(async {
        let delivered = replies
            .deliver_staged(&context, &stored.reply, Outgoing::default())
            .await;
        assert!(delivered.is_ok());
        settle_detached(
            &tracker,
            &questions,
            &context,
            QuestionSettlement::Delivered,
        )
        .await
    }));
    while super::sent(&replies).len() != 1 || tracker.len() != 1 {
        tokio::select! {
            biased;
            _ = &mut job => panic!("settlement finished while the writer was held"),
            () = tokio::task::yield_now() => {}
        }
    }
    drop(job);
    release.send(()).expect("release the held writer");
    tracker.close();
    tracker.wait().await;
    let settled = repository
        .load_reply("drop-1")
        .await
        .expect("load")
        .expect("row");
    assert_eq!(settled.state, ReplyState::Delivered);
}

#[tokio::test]
async fn awaited_settlement_reports_success() {
    let state = TempState::open().await;
    let (questions, repository) = staged_notice(&state, "block-1").await;
    let tracker = TaskTracker::new();
    let blocked = settle_detached(
        &tracker,
        &questions,
        &meta("block-1"),
        QuestionSettlement::Blocked,
    )
    .await;
    assert!(blocked);
    let stored = repository
        .load_reply("block-1")
        .await
        .expect("load")
        .expect("row");
    assert_eq!(stored.state, ReplyState::Blocked);
}

#[test]
fn outbox_errors_choose_the_previous_replies() {
    let deleted = question::Error::Usage(usage::Error::SessionDeleted);
    let deleting = question::Error::Usage(usage::Error::SessionDeletionInProgress);
    let conflict =
        question::Error::Usage(usage::Error::Binding(SessionError::ThreadBindingConflict));
    let owner = question::Error::Usage(usage::Error::Binding(
        SessionError::ThreadBindingOwnerUnavailable,
    ));
    assert_eq!(
        ErrorReply::of(&deleted),
        ErrorReply::Notice {
            key: "bot.session.errors.deleted_active",
            failure_log: "send_deleted_active_session_message_failed",
        }
    );
    assert_eq!(
        ErrorReply::of(&deleting),
        ErrorReply::Notice {
            key: "bot.session.errors.delete_retry_required",
            failure_log: "send_session_deletion_in_progress_message_failed",
        }
    );
    let sqlstates = [&conflict, &owner].map(|error| match ErrorReply::of(error) {
        ErrorReply::ThreadBinding { sqlstate } => sqlstate,
        ErrorReply::Notice { .. } | ErrorReply::Unreported => "",
    });
    assert_eq!(
        sqlstates,
        [
            SessionError::ThreadBindingConflict.thread_binding_sql_state(),
            SessionError::ThreadBindingOwnerUnavailable.thread_binding_sql_state(),
        ]
        .map(Option::unwrap_or_default)
    );
    assert!(!sqlstates.contains(&""));
    assert_eq!(
        ErrorReply::of(&question::Error::LookupExpired),
        ErrorReply::Unreported
    );
    assert_eq!(
        ErrorReply::of(&question::Error::IdentityRequired),
        ErrorReply::Unreported
    );
}

#[test]
fn paid_work_refusals_map_to_the_previous_outcomes() {
    assert_eq!(
        refusal_outcome(Refusal::Contention { notified: true }),
        None
    );
    assert_eq!(
        refusal_outcome(Refusal::Contention { notified: false }),
        Some(Outcome::Failed)
    );
    assert_eq!(refusal_outcome(Refusal::Invariant), Some(Outcome::Failed));
}

#[tokio::test]
async fn refusals_reach_the_job_that_raised_them() {
    let stage = CommandStage::default();
    Attribution::Job(stage.clone())
        .scope(async { Attribution::report(Outcome::Failed) })
        .await;
    assert_eq!(stage.reported(), Outcome::Failed);
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(async { Attribution::report(Outcome::Permanent) })
        .await;
    assert_eq!(processing.reported(), Outcome::Permanent);
}

#[test]
fn unattributed_reports_are_logged_instead_of_lost() {
    let (logs, _guard) = Logs::capture();
    Attribution::report(Outcome::Failed);
    assert_eq!(logs.count("processing_outcome_unattributed"), 1);
}

#[test]
fn context_ids_are_shown_only_in_direct_chats() {
    let mut direct = meta("ids");
    direct.room_type = " directchat ".to_owned();
    assert_eq!(context_id_reply(&direct, "room-1"), "room-1");
    let open = MessageContext {
        room_type: "OpenMultiChat".to_owned(),
        ..meta("ids")
    };
    assert_eq!(context_id_reply(&open, "room-1"), DIRECT_CHAT_ONLY_REPLY);
}

#[tokio::test]
async fn large_replies_split_off_the_runtime_like_inline() {
    let paragraph = "가나다라마바사 ".repeat(400);
    let text = format!("{paragraph}\n\n").repeat(40);
    assert!(text.len() > 64 << 10);
    let started = Instant::now();
    assert_eq!(
        split_off_runtime(&text).await.expect("split reply text"),
        split_reply_text(&text)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn oversized_reference_attachments_parse_off_the_runtime_like_inline() {
    let quoted = "인용 ".repeat(40_000);
    let attachment =
        serde_json::json!({ "src_logId": "77", "src_type": "1", "src_message": quoted })
            .to_string();
    let message = IncomingMessage {
        message_type: "26".to_owned(),
        attachment,
        thread_id: "77".to_owned(),
        ..IncomingMessage::default()
    };
    let started = Instant::now();
    let parsed = parse_off_runtime(&message, ReferencedReply::parse)
        .await
        .expect("parse referenced reply");
    assert_eq!(parsed, ReferencedReply::parse(&message));
    assert!(parsed.is_some());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn rejected_command_jobs_count_under_the_previous_metric_name() {
    let metrics = crate::platform::observability::Metrics::default();
    let (logs, _guard) = Logs::capture();
    crate::bot::service::jobs::observe_command_queue_full(&metrics, "ask", &meta("full-1"));
    assert_eq!(
        super::counter(&metrics, "chat_bot_command_queue_full_total"),
        1
    );
    assert_eq!(logs.count("command_queue_full"), 1);
    assert_eq!(
        logs.field("command_queue_full", "user_id"),
        crate::platform::digest::log_ref("user-1")
    );
}

async fn reported_error(
    replies: &super::Replies<super::Transport>,
    error: &question::Error,
) -> Outcome {
    let stage = CommandStage::default();
    Attribution::Job(stage.clone())
        .scope(replies.question_error(&meta("err-1"), error))
        .await;
    stage.reported()
}

#[tokio::test]
async fn session_outbox_errors_send_their_notice_and_report_the_delivery() {
    let messages = super::catalog();
    for (error, key) in [
        (
            usage::Error::SessionDeleted,
            "bot.session.errors.deleted_active",
        ),
        (
            usage::Error::SessionDeletionInProgress,
            "bot.session.errors.delete_retry_required",
        ),
    ] {
        let error = question::Error::Usage(error);
        let delivered = super::replies(super::Transport::default());
        assert_eq!(reported_error(&delivered, &error).await, Outcome::Permanent);
        assert_eq!(super::bodies(&delivered), [messages.get(key, &[])]);
        let failed = super::replies(super::Transport::failing([true]));
        assert_eq!(reported_error(&failed, &error).await, Outcome::Permanent);
    }
}

#[tokio::test]
async fn thread_binding_outbox_errors_send_the_failure_reply_and_count_the_code() {
    let messages = super::catalog();
    for source in [
        SessionError::ThreadBindingConflict,
        SessionError::ThreadBindingOwnerUnavailable,
    ] {
        let replies = super::replies(super::Transport::default());
        let error = question::Error::Usage(usage::Error::Binding(source));
        assert_eq!(reported_error(&replies, &error).await, Outcome::Permanent);
        assert_eq!(
            super::bodies(&replies),
            [messages.get("bot.errors.generation_failed", &[])]
        );
        let code =
            ThreadBindingCode::classify(source.thread_binding_sql_state().unwrap_or_default());
        assert_ne!(code, ThreadBindingCode::Other);
        let scrape = super::exposition(replies.metrics());
        let line = format!(
            "chat_bot_session_thread_binding_failures_total{{code=\"{}\"}} 1",
            code.as_str()
        );
        assert!(scrape.lines().any(|entry| entry == line), "{line}");
    }
}

#[tokio::test]
async fn unreported_outbox_errors_send_nothing_and_fail_the_message() {
    let replies = super::replies(super::Transport::default());
    assert_eq!(
        reported_error(&replies, &question::Error::LookupExpired).await,
        Outcome::Failed
    );
    assert_eq!(super::bodies(&replies), Vec::<String>::new());
}

type Reported = mpsc::UnboundedSender<Outcome>;
type Paid = Arc<(Limiter, super::Replies<super::Transport>)>;

fn paid_job(paid: Paid, reported: &Reported) -> ChildJob {
    let reported = reported.clone();
    ChildJob {
        kind: "test",
        timeout: Duration::from_secs(5),
        max_queue_age: Duration::from_secs(5),
        paid_work: None,
        run: Box::new(move |context| {
            Box::pin(async move {
                let (limiter, replies) = paid.as_ref();
                let admitted =
                    admit_reported(limiter, replies, &context, ExecutionLane::Standard).await;
                assert!(admitted.is_none());
            })
        }),
        settle: Box::new(move |_, outcome| {
            Box::pin(async move {
                let stage = Attribution::stage().unwrap_or_default();
                reported.send(stage.reported()).ok();
                outcome.into()
            })
        }),
    }
}

fn paid_fixture() -> Paid {
    let limits = Limits {
        max_waiters: 0,
        wait: Duration::from_millis(10),
        max_partitions: 16,
    };
    Arc::new((
        Limiter::new(limits),
        super::replies(super::Transport::default()),
    ))
}

fn single_worker_lane() -> Lane {
    let settings = LaneSettings {
        workers: 1,
        queue_capacity: 4,
        cleanup_timeout: Duration::from_secs(1),
        finalize_concurrency: 1,
        finalize_capacity: 4,
    };
    Lane::start("paid", settings).expect("lane")
}

fn on_another_lane(context: MessageContext) -> MessageContext {
    let partition = ExecutionPartition::resolve(
        &context.user_id,
        &context.room_id,
        &context.thread_id,
        ExecutionLane::Draw,
    );
    MessageContext {
        execution_partition: Some(partition),
        ..context
    }
}

#[tokio::test]
async fn paid_work_refusals_reach_the_lane_settlement() {
    let paid = paid_fixture();
    let held = paid
        .0
        .admit(&paid.1, &meta("paid-1"), ExecutionLane::Standard)
        .await
        .expect("first admission");
    let lane = single_worker_lane();
    let (tx, mut rx) = mpsc::unbounded_channel();
    for context in [on_another_lane(meta("paid-2")), meta("paid-3")] {
        assert!(
            lane.submit(
                &Processing::default(),
                &context,
                paid_job(Arc::clone(&paid), &tx)
            )
            .await
        );
    }
    let outcomes = [rx.recv().await, rx.recv().await];
    assert_eq!(
        outcomes,
        [
            Some(Outcome::Failed),
            Some(CommandStage::default().reported())
        ]
    );
    assert_eq!(
        super::bodies(&paid.1),
        [super::catalog().get("bot.errors.already_processing", &[])]
    );
    assert_eq!(
        super::counter(paid.1.metrics(), "chat_bot_bot_already_processing_total"),
        1
    );
    drop(held);
    assert_eq!(
        lane.close(tokio::time::Instant::now() + Duration::from_secs(1))
            .await,
        Ok(())
    );
}

#[test]
fn service_events_render_under_the_previous_metric_names() {
    let metrics = crate::platform::observability::Metrics::default();
    let names = [
        (Event::BotIgnored, "chat_bot_bot_ignored_total"),
        (Event::BotUsageReply, "chat_bot_bot_usage_replies_total"),
        (Event::BotAskAccepted, "chat_bot_bot_ask_accepted_total"),
        (
            Event::QuestionHelpCardsThrottled,
            "chat_bot_question_help_cards_throttled_total",
        ),
        (Event::GuardBlock, "chat_bot_guard_blocks_total"),
        (Event::BotSafetyBlocked, "chat_bot_bot_safety_blocked_total"),
        (
            Event::BotTemplateFailure,
            "chat_bot_bot_template_failures_total",
        ),
        (Event::BotReplyFailure, "chat_bot_bot_reply_failures_total"),
        (Event::BotAnswerReply, "chat_bot_bot_answer_replies_total"),
        (
            Event::BotAlreadyProcessing,
            "chat_bot_bot_already_processing_total",
        ),
        (
            Event::IrisWebhookRouteRejected,
            "chat_bot_iris_webhook_route_rejected_total",
        ),
        (Event::KakaoFeedEvent, "chat_bot_kakao_feed_event_total"),
        (Event::CommandQueueFull, "chat_bot_command_queue_full_total"),
    ];
    for (event, _) in names {
        metrics.count(event);
    }
    for (_, name) in names {
        assert_eq!(super::counter(&metrics, name), 1, "{name}");
    }
}

#[tokio::test]
async fn unbroken_megabyte_replies_split_without_losing_text() {
    let text = "x".repeat(1 << 20);
    let started = Instant::now();
    let parts = split_off_runtime(&text).await.expect("split reply text");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(parts.len() > 1);
    assert_eq!(parts.concat(), text);
}

#[tokio::test]
async fn reference_attachments_at_the_size_cap_parse_within_budget() {
    let empty =
        serde_json::json!({ "src_logId": "77", "src_type": "1", "src_message": "" }).to_string();
    let filler = "a".repeat(MAX_ATTACHMENT_BYTES - empty.len());
    let attachment =
        serde_json::json!({ "src_logId": "77", "src_type": "1", "src_message": filler })
            .to_string();
    assert_eq!(attachment.len(), MAX_ATTACHMENT_BYTES);
    let message = IncomingMessage {
        message_type: "26".to_owned(),
        attachment,
        thread_id: "77".to_owned(),
        ..IncomingMessage::default()
    };
    let started = Instant::now();
    let parsed = parse_off_runtime(&message, ReferencedReply::parse)
        .await
        .expect("parse referenced reply");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(parsed, ReferencedReply::parse(&message));
    assert!(parsed.is_some());
}

#[tokio::test]
async fn disabled_escalation_counts_but_never_mutes() {
    use crate::bot::abuse::{Outcome, StateTracker};
    use crate::bot::service::escalation::Tracker;
    let disabled: Option<StateTracker> = None;
    for _ in 0..64 {
        assert_eq!(
            disabled.record("room:user").await.ok(),
            Some(Outcome::Counted)
        );
    }
    assert_eq!(disabled.muted("room:user").await.ok(), Some(false));
}

#[tokio::test]
async fn an_interrupted_receipt_waits_at_most_the_cleanup_budget_for_writer_admission() {
    let state = TempState::open().await;
    let (_, repository) = staged_notice(&state, "bounded").await;
    let questions = Replies::new(
        repository.clone(),
        Timeouts {
            lookup: Duration::from_secs(1),
            write: Duration::from_secs(3600),
        },
    );
    let tracker = TaskTracker::new();
    let recorder = CommandStage::with_cleanup_timeout(Duration::from_secs(2));
    let context = meta("bounded");
    let release = state.hold_writer().await;
    tokio::time::pause();
    let mut job = Box::pin(Attribution::Job(recorder.clone()).scope(settle_detached(
        &tracker,
        &questions,
        &context,
        QuestionSettlement::Delivered,
    )));
    tokio::select! {
        biased;
        _ = &mut job => panic!("writer is held"),
        () = std::future::ready(()) => {}
    }
    drop(job);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(3)).await;
    let joined = tokio::time::timeout(Duration::from_secs(1), recorder.join_receipts()).await;
    tokio::time::resume();
    release.send(()).expect("release");
    joined.expect("the detached task exceeded cleanup");
    assert_eq!(recorder.reported(), Outcome::Failed);
    tracker.close();
    tracker.wait().await;
    assert_eq!(
        repository
            .load_reply("bounded")
            .await
            .expect("load")
            .expect("notice")
            .state,
        ReplyState::Staged
    );
    state.close().await;
}
