use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use chatbot_emoticon::parse::CommandKind;
use chatbot_features::types::MessageContext;
use chatbot_observability::answermetrics::FirstProgressOutcome;
use chatbot_observability::llmmetrics::{FailureReason, InputTokenPreflightReason};
use chatbot_provider::ai::{
    CompletionResult, DeadlineExceeded, GenerationError, StatusError, TransportError, Video,
    VideoClip, VideoProcessing,
};
use chatbot_session::memoryv2::PatchGenerationError;
use chatbot_session::{CompactError, StoreError};

use crate::answer::cache::{SHARED_PROMPT_CACHE_KEY, prompt_cache_key};
use crate::answer::delivery::should_mention;
use crate::answer::failure::{GenerationFailure, VIDEO_GENERATION_FAILED, status_reason};
use crate::answer::output::{compact_casual_text, is_casual_prompt};
use crate::answer::progress::{NoticeTimes, sent_observation};
use crate::answer::video::{
    clip_from_text, fitted_fps, format_timestamp, fps_target, select_processing, static_fps_cap,
};

fn clip(start: u64, end: u64) -> Option<VideoClip> {
    VideoClip::new(Duration::from_secs(start), Duration::from_secs(end))
}

#[test]
fn video_clip_from_text() {
    for (text, want) in [
        (
            "https://youtu.be/J-uSa6gguww 1:20:00~1:35:00 번역해줘",
            clip(4800, 5700),
        ),
        ("2:20:00부터 2:35:00까지 요약", clip(8400, 9300)),
        ("12:30 - 15:00 구간", clip(750, 900)),
        ("140:00～154:20 내용", clip(8400, 9260)),
        ("1:20~1:35만 봐줘", clip(80, 95)),
        ("0:10~0:20, 0:30~0:40 비교해줘", None),
        ("1:35:00~1:20:00 요약", None),
        ("1:00~2:00:00:00 요약", None),
        ("이 영상 전체를 요약해줘", None),
    ] {
        assert_eq!(clip_from_text(text), want, "{text}");
    }
}

#[test]
fn video_clip_scan_is_linear_on_adversarial_text() {
    let text = "1:00~".repeat(200_000);
    let started = std::time::Instant::now();
    assert_eq!(clip_from_text(&text), None);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn timestamps_format_like_the_prompt_instruction() {
    assert_eq!(format_timestamp(Duration::from_secs(80)), "0:01:20");
    assert_eq!(format_timestamp(Duration::from_mins(140)), "2:20:00");
}

fn video(duration: Option<u64>) -> Video {
    Video {
        url: "https://youtu.be/J-uSa6gguww".to_owned(),
        processing: VideoProcessing::Static,
        duration: duration.map(Duration::from_secs),
    }
}

#[test]
fn static_frames_are_capped_by_total_duration() {
    assert_eq!(static_fps_cap(&[video(Some(7200))]), Some(0.75));
    assert_eq!(static_fps_cap(&[video(Some(180))]), None);
    assert_eq!(static_fps_cap(&[video(None)]), None);
}

#[test]
fn processing_follows_estimated_duration() {
    let mut videos = vec![video(None), video(None)];
    let durations = [Duration::from_mins(3), Duration::from_mins(15)];
    assert_eq!(select_processing(&mut videos, &durations, false), 1);
    assert_eq!(videos[0].processing, VideoProcessing::Static);
    assert_eq!(videos[1].processing, VideoProcessing::Agentic);
    let mut clipped = vec![video(None)];
    assert_eq!(select_processing(&mut clipped, &durations[1..], true), 0);
    assert_eq!(clipped[0].processing, VideoProcessing::Static);
}

#[test]
fn frame_fitting_stays_under_the_target() {
    assert_eq!(fps_target(1_000_000), 970_000);
    let per_fps = (2_000_000.0 - 10_000.0) / 0.9;
    let fixed = 2_000_000.0 - per_fps;
    let fps = fitted_fps(2_000_000, 10_000, 1.0, fps_target(1_000_000));
    assert!(fps > 0.1 && fps < 1.0, "{fps}");
    assert!(fps.mul_add(per_fps, fixed) <= 970_000.0, "{fps}");
    assert!((fps + 0.01).mul_add(per_fps, fixed) > 970_000.0, "{fps}");
    assert!((fitted_fps(i64::MAX, 0, 1.0, i64::MAX) - 1.0).abs() < 0.02);
    assert!((fitted_fps(100, 100, 1.0, 50) - 0.1).abs() < f64::EPSILON);
}

#[test]
fn mention_targets_generated_answers_only() {
    assert!(should_mention(CommandKind::Ask, true));
    assert!(should_mention(CommandKind::AskImage, true));
    assert!(!should_mention(CommandKind::Ask, false));
}

#[test]
fn prompt_cache_key_is_shared_across_conversations() {
    let mut context = MessageContext::default();
    assert_eq!(prompt_cache_key(&context), "");
    for set in [
        |context: &mut MessageContext| context.room_id = "room".to_owned(),
        |context: &mut MessageContext| context.user_id = "7".to_owned(),
        |context: &mut MessageContext| context.active_session_id = "s".to_owned(),
    ] {
        let mut scoped = MessageContext::default();
        set(&mut scoped);
        assert_eq!(prompt_cache_key(&scoped), SHARED_PROMPT_CACHE_KEY);
    }
    context.room_id = "r".repeat(1000);
    assert!(prompt_cache_key(&context).len() <= 64);
}

#[test]
fn preflight_reasons_are_bounded() {
    for (status, code, want) in [
        (
            400,
            "invalid_value",
            InputTokenPreflightReason::InvalidRequest,
        ),
        (
            400,
            "unknown_parameter",
            InputTokenPreflightReason::InvalidRequest,
        ),
        (400, "", InputTokenPreflightReason::Provider4xx),
        (404, "", InputTokenPreflightReason::NotFound),
        (
            422,
            "invalid_type",
            InputTokenPreflightReason::InvalidRequest,
        ),
        (429, "", InputTokenPreflightReason::RateLimited),
        (503, "", InputTokenPreflightReason::Provider5xx),
    ] {
        assert_eq!(status_reason(status, code), want, "{status} {code}");
    }
}

fn failed_compaction(cause: CompactError) -> GenerationFailure {
    GenerationFailure::Compaction(StoreError::Compact(cause))
}

fn failed_patch(source: impl Error + Send + Sync + 'static) -> GenerationFailure {
    let generation = GenerationError::new(CompletionResult::default(), source);
    failed_compaction(CompactError::Provider(Arc::new(
        PatchGenerationError::Generation(generation),
    )))
}

#[test]
fn compaction_failures_are_classified_by_their_cause() {
    for (failure, want) in [
        (
            failed_patch(StatusError::new("patch", 429)),
            FailureReason::RateLimited,
        ),
        (
            failed_patch(StatusError::new("patch", 503)),
            FailureReason::Provider5xx,
        ),
        (
            failed_patch(TransportError::new("patch", false)),
            FailureReason::TransportError,
        ),
        (
            failed_patch(DeadlineExceeded),
            FailureReason::DeadlineExceeded,
        ),
        (
            failed_compaction(CompactError::Restricted),
            FailureReason::GeneratorError,
        ),
        (
            failed_compaction(CompactError::FullyOmitted),
            FailureReason::GeneratorError,
        ),
        (
            failed_compaction(CompactError::Timeout),
            FailureReason::DeadlineExceeded,
        ),
        (
            GenerationFailure::Compaction(StoreError::StartTimeout),
            FailureReason::DeadlineExceeded,
        ),
    ] {
        assert_eq!(failure.reason(), want, "{failure:?}");
        assert_eq!(
            failure.message_key("https://youtu.be/J-uSa6gguww 요약해줘"),
            VIDEO_GENERATION_FAILED,
            "{failure:?}"
        );
    }
}

#[test]
fn first_progress_uses_only_non_model_phases() {
    let source = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let context = MessageContext {
        source_created_at_ms: std::num::NonZeroU64::new(1_700_000_000_000),
        inbox_admitted_at: Some(source + Duration::from_secs(1)),
        processing_started_at: Some(source + Duration::from_secs(2)),
        ..MessageContext::default()
    };
    let times = NoticeTimes {
        notifier_started: source + Duration::from_secs(3),
        timer_fired: source + Duration::from_secs(13),
        confirmed: source + Duration::from_secs(14),
    };
    let observation = sent_observation(&context, times);
    assert_eq!(observation.outcome, FirstProgressOutcome::Sent);
    assert_eq!(observation.e2e_duration, Duration::from_secs(14));
    let phases: Vec<u64> = observation
        .phases
        .iter()
        .map(|phase| phase.duration.as_secs())
        .collect();
    assert_eq!(phases, [1, 1, 1, 10, 1]);
}

#[test]
fn first_progress_rejects_invalid_source_timing() {
    let now = std::time::SystemTime::now();
    let ms = |time: std::time::SystemTime| {
        i64::try_from(
            time.duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or_default()
    };
    for source_ms in [
        0,
        ms(now + Duration::from_mins(1)),
        ms(now - Duration::from_hours(25)),
    ] {
        let context = MessageContext {
            source_created_at_ms: MessageContext::positive_ms(source_ms),
            inbox_admitted_at: Some(now),
            processing_started_at: Some(now),
            ..MessageContext::default()
        };
        let times = NoticeTimes {
            notifier_started: now,
            timer_fired: now,
            confirmed: now,
        };
        assert_eq!(
            sent_observation(&context, times).outcome,
            FirstProgressOutcome::InvalidSourceTime
        );
    }
}

#[test]
fn casual_prompts_get_compact_replies() {
    assert!(is_casual_prompt("ㅎㅇ"));
    assert!(!is_casual_prompt("오늘 서울 날씨 알려줘"));
    assert!(!is_casual_prompt(&"ㅎ".repeat(2000)));
    assert_eq!(compact_casual_text("안녕하세요!"), "안녕하세요!");
    assert_eq!(
        compact_casual_text("고객님\n  첫\t번째  \n사용자님\n두 번째\n고객님\n검증된 출처\n무시"),
        "첫 번째\n\n두 번째"
    );
}

#[test]
fn text_helpers_finish_quickly_on_large_inputs() {
    let started = std::time::Instant::now();
    assert!(!is_casual_prompt(&"ㅎ".repeat(1 << 19)));
    let chrome = "검증된 출처\n안녕하세요!\n".repeat(50_000);
    assert_ne!(compact_casual_text(&chrome), "");
    let mut messages: Vec<chatbot_provider::ai::Message> = (0..20_000)
        .map(|index| {
            chatbot_provider::ai::Message::new(chatbot_provider::ai::Role::User, index.to_string())
        })
        .collect();
    let extra =
        vec![chatbot_provider::ai::Message::new(chatbot_provider::ai::Role::Developer, "e"); 2_000];
    crate::answer::context::insert_context(&mut messages, &extra);
    assert_eq!(messages.len(), 22_000);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}
