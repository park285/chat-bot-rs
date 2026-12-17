use std::time::Duration;

use chatbot_commands::answer;
use chatbot_commands::sessioncmd::Limits;
use chatbot_platform::errorchain::Chain;
use chatbot_provider::config::{Command, Draw, Pool};
use serde_json::{Map, Value};

use super::{Attached, Options, OptionsError};
use crate::core::StartError;

const fn secs(value: u64) -> Duration {
    Duration::from_secs(value)
}

const fn pool(workers: usize) -> Pool {
    Pool {
        workers,
        queue_capacity: 32,
        attempt_timeout: secs(60),
        max_queue_age: secs(30),
        cleanup_timeout: secs(15),
        finalize_concurrency: 4,
        finalize_capacity: 132,
    }
}

fn baseline() -> Options {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    Options {
        command: Command {
            workers: 4,
            queue_capacity: 128,
            max_queue_age: secs(30),
            ask_timeout: secs(195),
            image_timeout: secs(135),
            stock_timeout: secs(30),
            cleanup_timeout: secs(15),
            finalize_concurrency: 4,
            finalize_capacity: 132,
        },
        summary: pool(2),
        draw: Draw {
            enabled: false,
            pool: pool(2),
            primary_timeout: secs(60),
            cleanup_reserve: secs(5),
        },
        answer: answer::Settings {
            generation_timeout: secs(180),
            vision_timeout: secs(90),
            grounding_timeout: Duration::ZERO,
            first_notice_delay: secs(10),
            second_notice_delay: secs(40),
            append_timeout: secs(3),
            image_vision_min_budget: secs(30),
            chat_model: "chat".to_owned(),
            image_model: Some("image".to_owned()),
            native_web_search: false,
            response_schema: schema,
        },
        image_vision_timeout: secs(90),
        sessions: Limits {
            max_count: 50,
            max_list: 20,
            max_pinned: 10,
        },
        lookup_timeout: secs(2),
        mention_inbox: false,
    }
}

type Mutation = fn(&mut Options);
type Case = (&'static str, Mutation, &'static str);

const CASES: [Case; 32] = [
    ("baseline", |_| {}, ""),
    (
        "generation",
        |o| o.answer.generation_timeout = Duration::ZERO,
        "validate service options: validate worker options: generation timeout must be positive",
    ),
    (
        "first_delay",
        |o| o.answer.first_notice_delay = Duration::ZERO,
        "validate service options: validate worker options: stream notify first delay must be positive",
    ),
    (
        "second_delay",
        |o| o.answer.second_notice_delay = Duration::ZERO,
        "validate service options: validate worker options: stream notify second delay must be positive",
    ),
    (
        "vision",
        |o| o.image_vision_timeout = Duration::ZERO,
        "validate service options: validate worker options: image vision timeout must be positive",
    ),
    (
        "vision_budget",
        |o| o.answer.image_vision_min_budget = Duration::ZERO,
        "validate service options: validate worker options: image vision min budget must be positive",
    ),
    (
        "append",
        |o| o.answer.append_timeout = Duration::ZERO,
        "validate service options: validate worker options: session append timeout must be positive",
    ),
    (
        "lookup",
        |o| o.lookup_timeout = Duration::ZERO,
        "validate service options: validate worker options: question status lookup timeout must be positive",
    ),
    (
        "command_age",
        |o| o.command.max_queue_age = Duration::ZERO,
        "validate service options: validate worker options: command max queue age must be positive",
    ),
    (
        "command_cleanup",
        |o| o.command.cleanup_timeout = Duration::ZERO,
        "validate service options: validate worker options: command cleanup timeout must be positive",
    ),
    (
        "command_stock",
        |o| o.command.stock_timeout = Duration::ZERO,
        "validate service options: validate worker options: command stock timeout must be positive",
    ),
    (
        "summary_job",
        |o| o.summary.attempt_timeout = Duration::ZERO,
        "validate service options: validate worker options: summary job timeout must be positive",
    ),
    (
        "summary_age",
        |o| o.summary.max_queue_age = Duration::ZERO,
        "validate service options: validate worker options: summary max queue age must be positive",
    ),
    (
        "summary_cleanup",
        |o| o.summary.cleanup_timeout = Duration::ZERO,
        "validate service options: validate worker options: summary cleanup timeout must be positive",
    ),
    (
        "draw_job",
        |o| {
            o.draw.enabled = true;
            o.draw.pool.attempt_timeout = Duration::ZERO;
        },
        "validate service options: validate worker options: draw job timeout must be positive",
    ),
    (
        "draw_age",
        |o| {
            o.draw.enabled = true;
            o.draw.pool.max_queue_age = Duration::ZERO;
        },
        "validate service options: validate worker options: draw max queue age must be positive",
    ),
    (
        "draw_cleanup",
        |o| {
            o.draw.enabled = true;
            o.draw.pool.cleanup_timeout = Duration::ZERO;
        },
        "validate service options: validate worker options: draw cleanup timeout must be positive",
    ),
    (
        "draw_disabled_zero",
        |o| {
            o.draw.pool.attempt_timeout = Duration::ZERO;
            o.draw.pool.workers = 0;
        },
        "",
    ),
    (
        "session_count",
        |o| o.sessions.max_count = 0,
        "validate service options: validate session limits: session max count, list size and pinned must be positive",
    ),
    (
        "session_list",
        |o| o.sessions.max_list = 0,
        "validate service options: validate session limits: session max count, list size and pinned must be positive",
    ),
    (
        "session_pinned",
        |o| o.sessions.max_pinned = 0,
        "validate service options: validate session limits: session max count, list size and pinned must be positive",
    ),
    (
        "ask_budget",
        |o| o.command.ask_timeout = secs(1),
        "validate service options: validate command ask timeout budget: command.ask_timeout_ms must be >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms; actual=1000 required=195000 (AI_STREAM_TIMEOUT=180000 + command.cleanup_timeout_ms=15000)",
    ),
    (
        "image_budget",
        |o| o.command.image_timeout = secs(1),
        "validate service options: validate command image timeout budget: command.image_timeout_ms must be >= cumulative_image_download_budget + IMAGE_VISION_TIMEOUT + execution_margin; actual=1000 required=135000 (cumulative_image_download_budget=30000 + IMAGE_VISION_TIMEOUT=90000 + execution_margin=15000)",
    ),
    (
        "schema",
        |o| o.answer.response_schema.clear(),
        "validate service options: structured output schema is required",
    ),
    (
        "command_workers",
        |o| o.command.workers = 0,
        "create command worker pool: create command managed pool: managed worker pool: workers must be in 1..4096",
    ),
    (
        "command_queue",
        |o| o.command.queue_capacity = 0,
        "create command worker pool: create command managed pool: managed worker pool: queue size must be in 1..1048576",
    ),
    (
        "finalize_concurrency",
        |o| o.command.finalize_concurrency = 0,
        "create command worker pool: create command managed pool: managed worker pool: finalize concurrency must be in 1..4096",
    ),
    (
        "finalize_capacity",
        |o| o.command.finalize_capacity = 3,
        "create command worker pool: create command managed pool: managed worker pool: finalize queue size must be in finalize concurrency..1048576",
    ),
    (
        "summary_workers",
        |o| o.summary.workers = 0,
        "create summary worker pool: create chat summary managed pool: managed worker pool: workers must be in 1..4096",
    ),
    (
        "draw_workers",
        |o| {
            o.draw.enabled = true;
            o.draw.pool.workers = 0;
        },
        "create draw worker pool: create draw managed pool: managed worker pool: workers must be in 1..4096",
    ),
    (
        "ask_zero",
        |o| o.command.ask_timeout = Duration::ZERO,
        "validate service options: validate command ask timeout budget: command.ask_timeout_ms must be positive; actual=0",
    ),
    (
        "image_zero",
        |o| o.command.image_timeout = Duration::ZERO,
        "validate service options: validate command image timeout budget: command.image_timeout_ms must be positive; actual=0",
    ),
];

fn refusal(options: &Options, attached: Attached) -> String {
    options
        .validate(attached)
        .err()
        .map_or_else(String::new, |error| {
            Chain(&StartError::Options(error)).to_string()
        })
}

#[test]
fn option_sets_are_refused_with_the_previous_messages() {
    for (name, mutate, expected) in CASES {
        let mut options = baseline();
        mutate(&mut options);
        let attached = Attached {
            draw: true,
            ..Attached::default()
        };
        assert_eq!(refusal(&options, attached), expected, "{name}");
    }
}

#[test]
fn mention_inbox_requires_its_repository() {
    let mut options = baseline();
    options.mention_inbox = true;
    assert_eq!(
        refusal(&options, Attached::default()),
        "validate service options: validate mention inbox options: mention inbox repository is required when mention inbox is enabled"
    );
    assert_eq!(
        refusal(
            &options,
            Attached {
                mention_repository: true,
                grounder: false,
                draw: false,
            }
        ),
        ""
    );
}

#[test]
fn enabled_draw_without_its_parts_is_refused_before_any_lane_starts() {
    let mut options = baseline();
    options.draw.enabled = true;
    assert_eq!(
        refusal(&options, Attached::default()),
        "validate service options: validate draw options: image creator, state store and quota are required when draw is enabled"
    );
    let wired = Attached {
        draw: true,
        ..Attached::default()
    };
    assert_eq!(refusal(&options, wired), "");
    options.draw.enabled = false;
    assert_eq!(refusal(&options, Attached::default()), "");
}

#[test]
fn grounding_budget_counts_only_when_grounding_is_configured() {
    let mut options = baseline();
    options.answer.grounding_timeout = secs(600);
    assert_eq!(refusal(&options, Attached::default()), "");
    let grounded = Attached {
        mention_repository: false,
        grounder: true,
        draw: false,
    };
    assert!(
        refusal(&options, grounded)
            .starts_with("validate service options: validate command ask timeout budget:")
    );
    options.answer.grounding_timeout = Duration::ZERO;
    assert_eq!(refusal(&options, Attached::default()), "");
    assert_eq!(
        refusal(&options, grounded),
        "validate service options: validate worker options: web search grounding timeout must be positive"
    );
}

#[test]
fn several_invalid_durations_report_the_first_in_a_fixed_order() {
    let mut options = baseline();
    options.summary.cleanup_timeout = Duration::ZERO;
    options.answer.generation_timeout = Duration::ZERO;
    options.command.max_queue_age = Duration::ZERO;
    for _ in 0..8 {
        assert_eq!(
            options.validate(Attached::default()).err(),
            Some(OptionsError::NotPositive("generation timeout"))
        );
    }
}

#[test]
fn lock_timeouts_cover_all_reserved_finalizer_batches_and_slack() {
    let options = baseline();
    assert_eq!(options.ask_lock_timeout(), secs(30 + 195 + 33 * 15 + 15));
    assert_eq!(options.image_lock_timeout(), secs(30 + 135 + 33 * 15 + 15));
    assert_eq!(options.summary_lock_timeout(), secs(30 + 60 + 33 * 15 + 15));
    let draw = options.draw_settings(super::Exempt::default());
    assert_eq!(draw.quota_lease, secs(30 + 60 + 33 * 15 + 15));
}
