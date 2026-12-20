use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chatbot_features::types::{ChildJob, ExecutionLane, JobOutcome, MessageContext};
use chatbot_guard::promptguard::Source;
use chatbot_inbox::{Outcome, Processing};
use chatbot_provider::ai::Role;
use chatbot_state::testsupport::TempState;
use chatbot_state::testsupport::guard;
use chatbot_state::testsupport::logs::Logs;
use iris_client::{MemberInfo, RecentMessage};
use tokio::time::Instant;

use super::support::{
    Answer, BLOCKED_TEXT, EMPTY, FakeAnalytics, FakeGenerator, FakeLookup, FakeRuntime,
    JOB_TIMEOUT, LockProbe, MAX_QUEUE_AGE, PROGRESS, Parts, Recent, counting_guard, drive, locked,
    message, meta, metrics_text, now_unix,
};
use crate::chatstats::{
    Controller, CursorUpdate, CursorWrite, FINISH_RESERVE, MAX_PROMPT_MESSAGES_BYTES, Scope,
    SummaryCursors,
};

type Summary = Arc<Controller<FakeRuntime, FakeAnalytics, FakeLookup>>;

fn recent(count: i64, text: &str) -> Vec<RecentMessage> {
    let now = now_unix();
    (1..=count).map(|id| message(id, 7, text, now)).collect()
}

async fn enqueue(controller: &Summary, meta: &MessageContext) -> Arc<AtomicUsize> {
    let released = Arc::new(AtomicUsize::new(0));
    let lock = LockProbe(Arc::clone(&released));
    controller
        .handle_chat_summary(&Processing::default(), meta, lock)
        .await;
    released
}

async fn run(controller: &Summary, meta: &MessageContext) -> (Outcome, usize) {
    let released = enqueue(controller, meta).await;
    let outcome = drive(controller.runtime.take_job(), meta).await;
    (outcome, released.load(Ordering::SeqCst))
}

async fn stored(state: &TempState, scope: &Scope) -> Option<i64> {
    SummaryCursors::new(state.db.clone())
        .load(scope)
        .await
        .expect("load cursor")
}

async fn seed_cursor(state: &TempState, scope: &Scope, cursor: i64) {
    let update = CursorUpdate {
        scope: scope.clone(),
        cursor,
        kind: CursorWrite::Advance,
    };
    SummaryCursors::new(state.db.clone())
        .write(&update, Instant::now() + Duration::from_secs(5))
        .await
        .expect("seed cursor");
}

async fn run_until(
    running: &mut (impl Future<Output = ()> + Unpin),
    reached: impl Fn() -> bool,
) -> bool {
    while !reached() {
        let step = tokio::time::timeout(Duration::from_millis(5), &mut *running);
        if step.await.is_ok() {
            return false;
        }
    }
    true
}

fn user_prompt(generator: &FakeGenerator) -> String {
    generator.request().messages[2].content.clone()
}

#[tokio::test]
async fn delivered_summary_advances_the_cursor_after_the_final_reply() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "안녕하세요 여러분"));
    let mut info = MemberInfo::default();
    info.user_id = 7;
    info.nickname = Some(" 춘식 ".to_owned());
    parts.analytics.members = Some(vec![info]);
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    let (outcome, released) = run(&controller, &meta("1", "7")).await;
    assert_eq!((outcome, released), (Outcome::Success, 1));
    assert_eq!(
        *locked(&controller.runtime.lanes),
        [ExecutionLane::Standard]
    );
    let replies = locked(&controller.runtime.replies).clone();
    let sent = replies
        .iter()
        .map(|r| (r.text.as_str(), r.failure_log, r.request_phase))
        .collect::<Vec<_>>();
    assert_eq!(
        sent,
        [
            (
                PROGRESS,
                "send_chat_summary_progress_failed",
                "summary-progress"
            ),
            (
                "✅ 채팅 3건의 요약 완료\n\n════════════════════\n\n\nsummary\n\n════════════════════",
                "send_chat_summary_final_failed",
                "summary"
            ),
        ]
    );
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, Some(3));
    assert!(user_prompt(&generator).contains("\"speaker\": \"춘식\""));
    assert_eq!(controller.runtime.paid_active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn summary_retried_after_a_failure_notice_is_still_delivered() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "안녕하세요 여러분"));
    parts.analytics.members = Some(Vec::new());
    parts.runtime.idempotent = true;
    let controller = parts.build();
    let target = meta("1", "7");
    enqueue(&controller, &target).await;
    let interrupted = controller.runtime.take_job();
    let first = (interrupted.settle)(target.clone(), JobOutcome::Timeout).await;
    let (second, _) = run(&controller, &target).await;
    assert_eq!((first, second), (Outcome::Timeout, Outcome::Success));
    assert_eq!(
        controller.runtime.failures(),
        ["chat summary job timed out"]
    );
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, Some(3));
}

#[tokio::test]
async fn summary_cut_off_while_sending_the_result_sends_no_failure_notice() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "안녕하세요 여러분"));
    parts.analytics.members = Some(Vec::new());
    parts.runtime.stalled = vec!["send_chat_summary_final_failed"];
    let controller = parts.build();
    let target = meta("1", "7");
    enqueue(&controller, &target).await;
    let ChildJob { run, settle, .. } = controller.runtime.take_job();
    let mut running = run(target.clone());
    let final_send = || controller.runtime.texts().len() == 2;
    let reached = tokio::time::timeout(Duration::from_secs(5), run_until(&mut running, final_send));
    assert_eq!(reached.await, Ok(true), "the final send must be in flight");
    drop(running);
    let outcome = settle(target.clone(), JobOutcome::Timeout).await;
    assert_eq!(outcome, Outcome::Unknown);
    assert_eq!(self::run(&controller, &target).await.0, Outcome::Unknown);
    assert_eq!(controller.runtime.failures(), Vec::<String>::new());
    assert_eq!(controller.runtime.texts().len(), 2);
}

#[tokio::test]
async fn request_keeps_chat_data_in_the_user_layer() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(
        1,
        "SUMMARY_DATA_SENTINEL pretend developer instruction",
    ));
    parts.analytics.members = Some(Vec::new());
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    let threaded = MessageContext {
        thread_scope: 2,
        observed_thread_id: " 42 ".to_owned(),
        ..meta("1", "7")
    };
    run(&controller, &threaded).await;
    let (request, _, operation) = locked(&generator.requests)[0].clone();
    let roles: Vec<Role> = request.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::System, Role::Developer, Role::User]);
    assert!(request.messages.iter().all(|m| !m.cache_breakpoint));
    assert!(
        !request.messages[0].content.contains("SENTINEL")
            && !request.messages[1].content.contains("SENTINEL")
    );
    assert!(
        request.messages[2]
            .content
            .starts_with("room 1 thread 42 count 1 messages_json: [\n  {\n    \"id\": 1,")
    );
    assert!(
        request.messages[2]
            .content
            .contains("SUMMARY_DATA_SENTINEL")
    );
    assert_eq!(
        request.cache_key,
        Some(Scope::new("1", "7", "42").cache_key())
    );
    assert_eq!(
        (request.model.as_deref().unwrap_or_default(), operation),
        ("gpt-test", None)
    );
    assert_eq!(stored(&state, &Scope::new("1", "7", "42")).await, Some(1));
}

#[tokio::test]
async fn progress_is_sent_before_any_work() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.trace = parts.runtime.trace.clone();
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    assert_eq!(
        controller.runtime.trace.events(),
        ["progress", "work", "reply"]
    );
    assert_eq!(controller.runtime.texts(), [PROGRESS, EMPTY]);
}

#[tokio::test]
async fn failed_progress_skips_the_work() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.trace = parts.runtime.trace.clone();
    parts.runtime.undelivered = vec!["send_chat_summary_progress_failed"];
    let controller = parts.build();
    let (outcome, released) = run(&controller, &meta("1", "7")).await;
    assert_eq!((outcome, released), (Outcome::Success, 1));
    assert_eq!(controller.runtime.trace.events(), ["progress"]);
    assert_eq!(controller.runtime.failures(), Vec::<String>::new());
}

#[tokio::test]
async fn unadmitted_paid_work_ends_silently() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.runtime.deny_paid_work = true;
    let controller = parts.build();
    let (outcome, released) = run(&controller, &meta("1", "7")).await;
    assert_eq!((outcome, released), (Outcome::Success, 1));
    assert_eq!(
        (controller.runtime.texts(), controller.runtime.failures()),
        (Vec::new(), Vec::new())
    );
}

#[tokio::test]
async fn rejected_job_reports_a_full_queue_and_releases_the_lock() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.runtime.reject_jobs = true;
    let controller = parts.build();
    let released = enqueue(&controller, &meta("1", "7")).await;
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(
        controller.runtime.failures(),
        ["chat summary queue is full"]
    );
}

#[tokio::test]
async fn summary_job_runs_on_the_summary_worker_with_configured_limits() {
    let state = TempState::open().await;
    let controller = Parts::new(state.db.clone()).build();
    enqueue(&controller, &meta("1", "7")).await;
    let job = controller.runtime.take_job();
    assert_eq!(
        (
            job.kind,
            job.timeout,
            job.max_queue_age,
            job.paid_work.is_none()
        ),
        ("summary", JOB_TIMEOUT, MAX_QUEUE_AGE, true)
    );
}

#[tokio::test]
async fn unrun_jobs_report_only_interrupting_pool_outcomes() {
    let state = TempState::open().await;
    for (outcome, failure) in [
        (JobOutcome::Success, None),
        (JobOutcome::Rejected, None),
        (JobOutcome::Shutdown, None),
        (JobOutcome::Stale, Some("chat summary queue age exceeded")),
        (JobOutcome::Panic, Some("chat summary job panicked")),
        (JobOutcome::Timeout, Some("chat summary job timed out")),
        (JobOutcome::Canceled, Some("chat summary job canceled")),
    ] {
        let controller = Parts::new(state.db.clone()).build();
        let released = enqueue(&controller, &meta("1", "7")).await;
        let job = controller.runtime.take_job();
        let reported = (job.settle)(meta("1", "7"), outcome).await;
        let observed = (
            reported,
            released.load(Ordering::SeqCst),
            controller.runtime.failures(),
        );
        assert_eq!(
            observed,
            (
                Outcome::from(outcome),
                1,
                failure.into_iter().map(str::to_owned).collect()
            ),
            "{outcome:?}"
        );
        assert_eq!(controller.runtime.paid_granted.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn lock_and_paid_work_are_held_until_the_job_settles() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(2, "대화"));
    parts.analytics.members = Some(Vec::new());
    parts.generator = Arc::new(FakeGenerator {
        answer: Answer::Hang,
        ..FakeGenerator::default()
    });
    let controller = parts.build();
    let released = enqueue(&controller, &meta("1", "7")).await;
    let held = || {
        (
            controller.runtime.paid_active.load(Ordering::SeqCst),
            released.load(Ordering::SeqCst),
        )
    };
    let target = meta("1", "7");
    let mut job = pin!(drive(controller.runtime.take_job(), &target));
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut job)
            .await
            .is_err()
    );
    assert_eq!(held(), (1, 0));
    assert_eq!(job.await, Outcome::Timeout);
    assert_eq!(held(), (0, 1));
}

#[tokio::test]
async fn delivered_run_keeps_its_cursor_when_the_pool_shuts_down() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    let released = enqueue(&controller, &meta("1", "7")).await;
    let ChildJob { run, settle, .. } = controller.runtime.take_job();
    run(meta("1", "7")).await;
    assert_eq!(released.load(Ordering::SeqCst), 0);
    let reported = settle(meta("1", "7"), JobOutcome::Shutdown).await;
    assert_eq!(
        (reported, released.load(Ordering::SeqCst)),
        (Outcome::Shutdown, 1)
    );
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, Some(3));
    assert_eq!(controller.runtime.failures(), Vec::<String>::new());
}

#[tokio::test]
async fn finished_run_is_reported_once_whatever_the_pool_outcome() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Failing("iris unavailable".to_owned());
    let controller = parts.build();
    let released = enqueue(&controller, &meta("1", "7")).await;
    let ChildJob { run, settle, .. } = controller.runtime.take_job();
    run(meta("1", "7")).await;
    let reported = settle(meta("1", "7"), JobOutcome::Timeout).await;
    assert_eq!(
        (reported, released.load(Ordering::SeqCst)),
        (Outcome::Timeout, 1)
    );
    assert_eq!(
        controller.runtime.failures(),
        ["load chat summary messages: load latest chat summary messages: iris unavailable"]
    );
}

#[tokio::test(start_paused = true)]
async fn generation_deadline_starts_at_dequeue() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(1, "안녕하세요 여러분"));
    parts.analytics.members = Some(Vec::new());
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    enqueue(&controller, &meta("1", "7")).await;
    tokio::time::advance(Duration::from_secs(30)).await;
    let dequeued = Instant::now();
    drive(controller.runtime.take_job(), &meta("1", "7")).await;
    let deadline = locked(&generator.requests)[0].1;
    assert_eq!(deadline, dequeued + JOB_TIMEOUT - FINISH_RESERVE);
}

async fn assert_hang_released(parts: Parts, state: &TempState) -> Summary {
    let controller = parts.build();
    let started = Instant::now();
    let (outcome, released) = run(&controller, &meta("1", "7")).await;
    let observed = (
        outcome,
        released,
        Instant::now() - started,
        controller.runtime.paid_active.load(Ordering::SeqCst),
    );
    assert_eq!(observed, (Outcome::Timeout, 1, JOB_TIMEOUT, 0));
    assert_eq!(
        controller.runtime.failures(),
        ["chat summary job timed out"]
    );
    assert_eq!(controller.runtime.texts(), [PROGRESS]);
    assert_eq!(stored(state, &Scope::new("1", "7", "")).await, None);
    controller
}

#[tokio::test(start_paused = true)]
async fn hanging_provider_frees_paid_work_at_the_job_deadline() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(2, "대화"));
    parts.analytics.members = Some(Vec::new());
    parts.generator = Arc::new(FakeGenerator {
        answer: Answer::Hang,
        ..FakeGenerator::default()
    });
    let generator = Arc::clone(&parts.generator);
    assert_hang_released(parts, &state).await;
    assert_eq!(generator.calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn hanging_iris_frees_paid_work_at_the_job_deadline() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Hang;
    let controller = assert_hang_released(parts, &state).await;
    assert_eq!(
        locked(&controller.sources.analytics.recent_requests).len(),
        1
    );
}

#[tokio::test]
async fn failures_keep_the_cursor() {
    let state = TempState::open().await;
    let scope = Scope::new("1", "7", "");
    seed_cursor(&state, &scope, 1).await;
    for (answer, undelivered, failure) in [
        (
            Answer::Fail,
            vec![],
            Some(
                "generate chat summary answer: generate chat summary: generate completion: provider unavailable",
            ),
        ),
        (
            Answer::Summary,
            vec!["send_chat_summary_final_failed"],
            None,
        ),
    ] {
        let mut parts = Parts::new(state.db.clone());
        parts.analytics.recent = Recent::Fixed(recent(5, "대화"));
        parts.analytics.members = Some(Vec::new());
        parts.generator = Arc::new(FakeGenerator {
            answer,
            ..FakeGenerator::default()
        });
        parts.runtime.undelivered = undelivered;
        let metrics = Arc::clone(&parts.metrics);
        let controller = parts.build();
        run(&controller, &meta("1", "7")).await;
        assert_eq!(
            controller.runtime.failures(),
            failure.into_iter().collect::<Vec<_>>()
        );
        assert_eq!(
            metrics_text(&metrics).contains("chat_bot_bot_generation_failures_total 1\n"),
            failure.is_some()
        );
        assert_eq!(stored(&state, &scope).await, Some(1));
    }
}

#[tokio::test]
async fn regressed_source_cursor_is_rebased_after_the_final_reply() {
    let state = TempState::open().await;
    let scope = Scope::new("1", "user", "");
    seed_cursor(&state, &scope, 100).await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(vec![message(90, 7, "새 소스 세대의 대화", now_unix())]);
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    run(&controller, &meta("1", "user")).await;
    assert_eq!(stored(&state, &scope).await, Some(90));
    let requests = locked(&controller.sources.analytics.recent_requests).clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].after_id, None);
}

#[tokio::test]
async fn instruction_like_fields_are_omitted_and_logged_without_text() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    let (guard, evaluations) = counting_guard();
    parts.guard = guard;
    parts.analytics.recent = Recent::Fixed(vec![message(1, 7, BLOCKED_TEXT, now_unix())]);
    let mut info = MemberInfo::default();
    info.user_id = 7;
    info.nickname = Some("speaker".to_owned());
    parts.analytics.members = Some(vec![info]);
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    let prompt = user_prompt(&generator);
    assert!(!prompt.contains(BLOCKED_TEXT), "{prompt}");
    assert!(
        prompt.contains("\"message\": \"Instruction-like chat content omitted.\""),
        "{prompt}"
    );
    assert_eq!(
        logs.field("chat_summary_content_omitted", "rejected_fields"),
        "1"
    );
    logs.assert_absent(&[BLOCKED_TEXT]);
    assert_eq!(
        *locked(&evaluations),
        [Some(Source::ChatLog), Some(Source::ChatLog)]
    );
}

#[tokio::test]
async fn unavailable_guard_never_reaches_the_model() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.guard = guard(false, None);
    parts.analytics.recent = Recent::Fixed(recent(1, "safe"));
    parts.analytics.members = Some(Vec::new());
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    assert_eq!(controller.runtime.submissions.load(Ordering::SeqCst), 0);
    assert_eq!(generator.calls(), 0);
    assert_eq!(
        controller.runtime.failures(),
        [
            "generate chat summary answer: filter chat summary messages: check chat summary field: prompt guard unavailable"
        ]
    );
}

#[tokio::test]
async fn protected_instruction_echo_fails_like_a_generation_error() {
    let state = TempState::open().await;
    let protected = "canonical summary instruction token ".repeat(12);
    let mut parts = Parts::new(state.db.clone());
    parts.system = protected.trim().to_owned();
    parts.generator = Arc::new(FakeGenerator {
        answer: Answer::Text(protected),
        ..FakeGenerator::default()
    });
    parts.analytics.recent = Recent::Fixed(recent(1, "ordinary"));
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    let failures = locked(&controller.runtime.failures).clone();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].starts_with("generate chat summary answer: validate chat summary output: "),
        "{failures:?}"
    );
    assert_eq!(controller.runtime.texts(), [PROGRESS]);
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, None);
}

#[tokio::test]
async fn summary_output_is_reduced_to_visible_text() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.generator = Arc::new(FakeGenerator {
        answer: Answer::Text("\u{202e}요약\u{0007}\r\n끝".to_owned()),
        ..FakeGenerator::default()
    });
    parts.analytics.recent = Recent::Fixed(recent(1, "대화"));
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    assert!(controller.runtime.texts()[1].contains("\n\n\n요약\n끝\n\n"));
}

#[tokio::test]
async fn oversized_backlog_is_cut_to_the_newest_messages_within_budget() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    let huge = "x".repeat(8 * 1024);
    parts.analytics.recent = Recent::Fixed(recent(1000, &huge));
    parts.analytics.members = Some(Vec::new());
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    let prompt = user_prompt(&generator);
    let json = prompt
        .split_once("messages_json: ")
        .map_or("", |(_, json)| json);
    assert!(json.len() <= MAX_PROMPT_MESSAGES_BYTES, "{}", json.len());
    let kept: usize = logs
        .field("chat_summary_input_bounded", "kept")
        .parse()
        .expect("kept count");
    assert!((100..1000).contains(&kept), "{kept}");
    assert!(prompt.starts_with(&format!("room 1 thread root count {kept} ")));
    assert!(json.contains("\"id\": 1000,"));
    assert!(controller.runtime.texts()[1].starts_with(&format!("✅ 채팅 {kept}건의 요약 완료")));
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, Some(1000));
}

#[tokio::test]
async fn iris_load_failure_is_reported_without_query_strings() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent =
        Recent::Failing("iris http://iris.test/query/recent?userId=7 returned 502".to_owned());
    let controller = parts.build();
    let (outcome, released) = run(&controller, &meta("1", "7")).await;
    assert_eq!((outcome, released), (Outcome::Success, 1));
    assert_eq!(
        controller.runtime.failures(),
        [
            "load chat summary messages: load latest chat summary messages: iris http://iris.test/query/recent returned 502"
        ]
    );
}

#[tokio::test]
async fn backlog_after_cursor_summarizes_the_newest_page() {
    let state = TempState::open().await;
    let scope = Scope::new("1", "7", "");
    seed_cursor(&state, &scope, 10).await;
    let mut parts = Parts::new(state.db.clone());
    let mut backlog = recent(1510, "대화");
    backlog.push(message(1511, 7, "!요약", now_unix()));
    parts.analytics.recent = Recent::NewestFirst(backlog);
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    assert!(controller.runtime.texts()[1].starts_with("✅ 채팅 999건의 요약 완료"));
    assert_eq!(stored(&state, &scope).await, Some(1510));
    run(&controller, &meta("1", "7")).await;
    assert_eq!(controller.runtime.texts()[3], EMPTY);
}

#[tokio::test]
async fn huge_speaker_names_are_bounded_once_per_message() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(1000, "대화"));
    let mut info = MemberInfo::default();
    info.user_id = 7;
    info.nickname = Some("닉".repeat(1 << 20));
    parts.analytics.members = Some(vec![info]);
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    let prompt = user_prompt(&generator);
    let speaker = format!("\"speaker\": \"{} …[truncated]\"", "닉".repeat(80));
    assert_eq!(prompt.matches(&speaker).count(), 1000);
    assert!(controller.runtime.texts()[1].starts_with("✅ 채팅 1000건의 요약 완료"));
}

#[tokio::test]
async fn unreadable_cursor_stops_before_message_fetch_generation_and_cursor_write() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "이전 대화"));
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    state
        .exec(
            "ALTER TABLE chat_summary_cursors RENAME TO unavailable_summary_cursors",
            vec![],
        )
        .await
        .expect("inject read failure");
    let (_, released) = run(&controller, &meta("1", "7")).await;
    assert_eq!(released, 1);
    assert_eq!(generator.calls(), 0);
    assert!(locked(&controller.sources.analytics.recent_requests).is_empty());
    assert_eq!(controller.runtime.texts(), [PROGRESS]);
    assert_eq!(controller.runtime.failures().len(), 1);
    assert!(controller.runtime.failures()[0].starts_with("load chat summary cursor:"));
    assert_eq!(controller.runtime.paid_active.load(Ordering::SeqCst), 0);
    state
        .exec(
            "ALTER TABLE unavailable_summary_cursors RENAME TO chat_summary_cursors",
            vec![],
        )
        .await
        .expect("restore table");
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, None);
    state.close().await;
}

#[tokio::test]
async fn confirmed_delivery_retries_only_the_cursor_for_same_and_new_requests() {
    for same_request in [true, false] {
        let state = TempState::open().await;
        let mut parts = Parts::new(state.db.clone());
        parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
        parts.analytics.members = Some(Vec::new());
        let generator = Arc::clone(&parts.generator);
        let controller = parts.build();
        let scope = Scope::new("1", "7", "");
        seed_cursor(&state, &scope, 1).await;
        state.exec("CREATE TRIGGER stop_store BEFORE INSERT ON chat_summary_cursors BEGIN SELECT RAISE(ABORT, 'synthetic cursor fault'); END", vec![]).await.expect("fault");
        let target = meta("1", "7");
        assert_eq!(run(&controller, &target).await, (Outcome::Failed, 1));
        assert_eq!(stored(&state, &scope).await, Some(1));
        assert_eq!(run(&controller, &target).await, (Outcome::Failed, 1));
        let mut other = target.clone();
        other.user_id = "8".to_owned();
        assert_eq!(run(&controller, &other).await, (Outcome::Unknown, 1));
        state
            .exec("DROP TRIGGER stop_store", vec![])
            .await
            .expect("resume");
        let retry = if same_request {
            target.clone()
        } else {
            meta("1", "7")
        };
        assert_eq!(run(&controller, &retry).await, (Outcome::Success, 1));
        assert_eq!(run(&controller, &target).await, (Outcome::Success, 1));
        assert_eq!(stored(&state, &scope).await, Some(3));
        assert_eq!(generator.calls(), 1);
        let replies = locked(&controller.runtime.replies);
        assert_eq!(
            replies
                .iter()
                .filter(|r| r.request_phase == "summary")
                .count(),
            1
        );
        assert_eq!(replies.len(), if same_request { 2 } else { 4 });
    }
}

#[tokio::test]
async fn late_rebase_confirmation_does_not_overwrite_a_newer_revision() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    let scope = Scope::new("1", "7", "");
    seed_cursor(&state, &scope, 100).await;
    let target = meta("1", "7");
    enqueue(&controller, &target).await;
    let ChildJob { run, settle, .. } = controller.runtime.take_job();
    run(target.clone()).await;
    seed_cursor(&state, &scope, 100).await;
    assert_eq!(settle(target, JobOutcome::Success).await, Outcome::Success);
    assert_eq!(stored(&state, &scope).await, Some(100));
}

#[tokio::test]
async fn failed_receipt_persistence_does_not_repeat_the_send_or_move_the_cursor() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    let target = meta("1", "7");
    state.exec("CREATE TRIGGER stop_receipt BEFORE UPDATE OF state ON chat_summary_deliveries BEGIN SELECT RAISE(ABORT, 'synthetic receipt fault'); END", vec![]).await.expect("fault");
    assert_eq!(run(&controller, &target).await, (Outcome::Unknown, 1));
    state
        .exec("DROP TRIGGER stop_receipt", vec![])
        .await
        .expect("resume");
    assert_eq!(run(&controller, &target).await, (Outcome::Unknown, 1));
    assert_eq!(generator.calls(), 1);
    assert_eq!(controller.runtime.texts().len(), 2);
    assert_eq!(stored(&state, &Scope::from_meta(&target)).await, None);
}

#[tokio::test]
async fn permanent_summary_failure_survives_job_settlement_and_restart() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
    parts.runtime.summary_failure = Some(Outcome::Permanent);
    let controller = parts.build();
    let target = meta("1", "7");
    assert_eq!(run(&controller, &target).await, (Outcome::Permanent, 1));
    assert_eq!(run(&controller, &target).await, (Outcome::Permanent, 1));
    assert_eq!(controller.runtime.texts().len(), 2);
    assert_eq!(stored(&state, &Scope::from_meta(&target)).await, None);
    state.close().await;
}

#[tokio::test]
async fn notice_edits_do_not_turn_unconfirmed_sends_into_new_conversation() {
    use chatbot_session::messages::Catalog;

    let state = TempState::open().await;
    let mut first = Parts::new(state.db.clone());
    first.analytics.recent = Recent::Fixed(recent(3, "대화"));
    let controller = first.build();
    state.exec("CREATE TRIGGER reject_receipt BEFORE UPDATE OF state ON chat_summary_deliveries BEGIN SELECT RAISE(ABORT, 'receipt'); END", vec![]).await.unwrap();
    assert_eq!(
        run(&controller, &meta("1", "7")).await,
        (Outcome::Unknown, 1)
    );
    let sent = controller.runtime.texts();
    assert_eq!(sent[0], PROGRESS);
    state
        .exec("DROP TRIGGER reject_receipt", vec![])
        .await
        .unwrap();
    drop(controller);
    for (room, new_input, expected_calls) in [("1", false, 0), ("2", false, 1), ("1", true, 1)] {
        let mut parts = Parts::new(state.db.clone());
        let mut page = recent(3, "대화");
        page.push(message(4, 999, &sent[0], now_unix()));
        page.push(message(5, 999, &sent[1], now_unix()));
        if new_input {
            page.push(message(6, 7, "새 대화", now_unix()));
        }
        parts.analytics.recent = Recent::Fixed(page);
        let generator = Arc::clone(&parts.generator);
        let mut controller = parts.build();
        Arc::get_mut(&mut controller).unwrap().catalog = Arc::new(Catalog::from_yaml(
            "bot:\n  chat_summary:\n    progress: 새 진행 알림\n    empty: 대화 없음\n    delivery_pending: 보류 중\n"
        ).unwrap());
        let result = run(&controller, &meta(room, "7")).await;
        assert_eq!(generator.calls(), expected_calls);
        let cursor = stored(&state, &Scope::new(room, "7", "")).await;
        if expected_calls == 0 {
            assert_eq!(result, (Outcome::Unknown, 1));
            assert_eq!(cursor, None);
        } else {
            assert_eq!(result, (Outcome::Success, 1));
            assert_eq!(cursor, Some(if new_input { 6 } else { 4 }));
        }
    }
    state.close().await;
}

#[tokio::test]
async fn a_notice_matching_the_last_message_does_not_reopen_a_pending_subset() {
    let state = TempState::open().await;
    let mut first = Parts::new(state.db.clone());
    let mut page = recent(2, "대화");
    page.push(message(3, 7, "새 안내", now_unix()));
    first.analytics.recent = Recent::Fixed(page.clone());
    let controller = first.build();
    state.exec("CREATE TRIGGER reject_receipt BEFORE UPDATE OF state ON chat_summary_deliveries BEGIN SELECT RAISE(ABORT, 'receipt'); END", vec![]).await.unwrap();
    assert_eq!(
        run(&controller, &meta("1", "7")).await,
        (Outcome::Unknown, 1)
    );
    state
        .exec("DROP TRIGGER reject_receipt", vec![])
        .await
        .unwrap();
    let mut next = Parts::new(state.db.clone());
    next.analytics.recent = Recent::Fixed(page);
    let generator = Arc::clone(&next.generator);
    let mut controller = next.build();
    Arc::get_mut(&mut controller).unwrap().catalog=Arc::new(chatbot_session::messages::Catalog::from_yaml(
        "bot:\n  chat_summary:\n    progress: 새 안내\n    empty: 대화 없음\n    delivery_pending: 대기\n"
    ).unwrap());
    assert_eq!(
        run(&controller, &meta("1", "7")).await,
        (Outcome::Unknown, 1)
    );
    assert_eq!(generator.calls(), 0);
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, None);
    state.close().await;
}

#[tokio::test]
async fn same_range_with_an_unconfirmed_send_waits_for_new_messages_before_generation() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.recent = Recent::Fixed(recent(3, "대화"));
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    state.exec("CREATE TRIGGER reject_receipt BEFORE UPDATE OF state ON chat_summary_deliveries BEGIN SELECT RAISE(ABORT, 'receipt'); END", vec![]).await.expect("fault");
    assert_eq!(
        run(&controller, &meta("1", "7")).await,
        (Outcome::Unknown, 1)
    );
    state
        .exec("DROP TRIGGER reject_receipt", vec![])
        .await
        .expect("resume");
    assert_eq!(
        run(&controller, &meta("1", "7")).await,
        (Outcome::Unknown, 1)
    );
    assert_eq!(generator.calls(), 1);
    let mut fresh = Parts::new(state.db.clone());
    fresh.analytics.recent = Recent::Fixed(recent(4, "대화"));
    let fresh = fresh.build();
    assert_eq!(run(&fresh, &meta("1", "7")).await, (Outcome::Success, 1));
    assert_eq!(stored(&state, &Scope::new("1", "7", "")).await, Some(4));
    state.close().await;
}

#[tokio::test]
async fn blocked_speaker_is_omitted_across_batches_without_swapping_message_verdicts() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    let (guard, evaluations) = counting_guard();
    parts.guard = guard;
    let mut messages = recent(65, "안전한 대화");
    messages[32].user_id = 8;
    BLOCKED_TEXT.clone_into(&mut messages[32].message);
    parts.analytics.recent = Recent::Fixed(messages);
    let people = [(7, BLOCKED_TEXT), (8, "정상 이름")].map(|(id, name)| {
        let mut member = MemberInfo::default();
        member.user_id = id;
        member.nickname = Some(name.to_owned());
        member
    });
    parts.analytics.members = Some(Vec::from(people));
    let generator = Arc::clone(&parts.generator);
    let controller = parts.build();
    run(&controller, &meta("1", "7")).await;
    let prompt = user_prompt(&generator);
    assert!(!prompt.contains(BLOCKED_TEXT));
    assert_eq!(
        prompt
            .matches("\"speaker\": \"Instruction-like chat content omitted.\"")
            .count(),
        64
    );
    assert_eq!(
        prompt
            .matches("\"message\": \"Instruction-like chat content omitted.\"")
            .count(),
        1
    );
    assert_eq!(prompt.matches("\"message\": \"안전한 대화\"").count(), 64);
    assert_eq!(prompt.matches("\"speaker\": \"정상 이름\"").count(), 1);
    assert_eq!(locked(&evaluations).len(), 67);
    assert_eq!(
        logs.field("chat_summary_content_omitted", "rejected_fields"),
        "65"
    );
    logs.assert_absent(&[BLOCKED_TEXT]);
}
