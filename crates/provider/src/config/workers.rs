use std::collections::BTreeMap;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use chatbot_platform::workerbudget::QUOTA_RELEASE_TIMEOUT;
use serde::{Deserialize, Serialize};
use workercontract::{
    CapacityMode, DurationMode, Identity, LoadedProfile, MAX_CONFIGURED_WORKERS,
    MAX_FIXED_DURATION_MS, MAX_QUEUE_CAPACITY_ITEMS, WorkerProfile, WorkerShape, shape_problems,
};

pub const SERVICE: &str = "chatbotrs";
pub const ROLE: &str = "bot";
pub const WEBHOOK_INBOX: &str = "webhook_inbox";
pub const COMMAND: &str = "command";
pub const DRAW: &str = "draw";
pub const SUMMARY: &str = "summary";
pub const COMPACTION: &str = "compaction";
const WORKER_IDS: [&str; 5] = [COMMAND, COMPACTION, DRAW, SUMMARY, WEBHOOK_INBOX];
const FIXED_BOUNDED: WorkerShape = WorkerShape {
    attempt_timeout: DurationMode::Fixed,
    capacity: CapacityMode::Bounded,
    max_age: DurationMode::Fixed,
};
const SHAPES: [(&str, WorkerShape); 5] = [
    (
        WEBHOOK_INBOX,
        WorkerShape {
            attempt_timeout: DurationMode::Fixed,
            capacity: CapacityMode::Unbounded,
            max_age: DurationMode::Fixed,
        },
    ),
    (
        COMMAND,
        WorkerShape {
            attempt_timeout: DurationMode::PerJob,
            capacity: CapacityMode::Bounded,
            max_age: DurationMode::Fixed,
        },
    ),
    (DRAW, FIXED_BOUNDED),
    (SUMMARY, FIXED_BOUNDED),
    (COMPACTION, FIXED_BOUNDED),
];
const MAX_FIXED_MS: i64 = MAX_FIXED_DURATION_MS.cast_signed();
const MAX_TERMINAL_RETENTION_MS: i64 = 30 * 86_400_000;
const MIN_STOCK_TIMEOUT_MS: i64 = 240_000;
const MIN_COMPACTION_ATTEMPT: Duration = Duration::from_secs(15);
const IRIS_MAX_DELIVERY_HORIZON_MS: i64 = 900_000;

pub const fn identity() -> Identity<'static> {
    Identity {
        service: SERVICE,
        role: ROLE,
        worker_ids: &WORKER_IDS,
    }
}

#[derive(Deserialize, Serialize)]
struct InboxSettings {
    prefetch_capacity: i64,
    cleanup_timeout_ms: i64,
    finalize_concurrency: i64,
    poll_interval_ms: i64,
    claim_batch_size: i64,
    processing_lease_ms: i64,
    retry_base_delay_ms: i64,
    max_attempts: i64,
    terminal_retention_ms: i64,
    prune_interval_ms: i64,
    prune_batch_size: i64,
    prune_max_batches: i64,
    admit_timeout_ms: i64,
    dedup_ttl_ms: i64,
    dedup_timeout_ms: i64,
    max_body_bytes: i64,
    shutdown_timeout_ms: i64,
}

#[derive(Deserialize, Serialize)]
struct CommandSettings {
    ask_timeout_ms: i64,
    image_timeout_ms: i64,
    stock_timeout_ms: i64,
    cleanup_timeout_ms: i64,
    finalize_concurrency: i64,
}

#[derive(Deserialize, Serialize)]
struct DrawSettings {
    cleanup_timeout_ms: i64,
    primary_timeout_ms: Option<i64>,
    cleanup_reserve_ms: i64,
    finalize_concurrency: i64,
}

#[derive(Deserialize, Serialize)]
struct PoolSettings {
    cleanup_timeout_ms: i64,
    finalize_concurrency: i64,
}

struct Settings {
    inbox: InboxSettings,
    command: CommandSettings,
    draw: DrawSettings,
    summary: PoolSettings,
    compaction: PoolSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pool {
    pub workers: usize,
    pub queue_capacity: usize,
    pub attempt_timeout: Duration,
    pub max_queue_age: Duration,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inbox {
    pub workers: usize,
    pub prefetch_capacity: usize,
    pub attempt_timeout: Duration,
    pub max_queue_age: Duration,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
    pub poll_interval: Duration,
    pub claim_batch_size: usize,
    pub processing_lease: Duration,
    pub retry_base_delay: Duration,
    pub max_attempts: u32,
    pub terminal_retention: Duration,
    pub prune_interval: Duration,
    pub prune_batch_size: usize,
    pub prune_max_batches: usize,
    pub admit_timeout: Duration,
    pub dedup_ttl: Duration,
    pub dedup_timeout: Duration,
    pub max_body_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub workers: usize,
    pub queue_capacity: usize,
    pub max_queue_age: Duration,
    pub ask_timeout: Duration,
    pub image_timeout: Duration,
    pub stock_timeout: Duration,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    pub enabled: bool,
    pub pool: Pool,
    pub primary_timeout: Duration,
    pub cleanup_reserve: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workers {
    pub profile: LoadedProfile,
    pub inbox: Inbox,
    pub command: Command,
    pub draw: Draw,
    pub summary: Pool,
    pub compaction: Pool,
    pub shutdown_timeout: Duration,
}

pub fn load(profile: &LoadedProfile) -> Result<Workers, String> {
    let settings = profile
        .decode_settings(|decoder| {
            Ok(Settings {
                inbox: decoder.decode(WEBHOOK_INBOX)?,
                command: decoder.decode(COMMAND)?,
                draw: decoder.decode(DRAW)?,
                summary: decoder.decode(SUMMARY)?,
                compaction: decoder.decode(COMPACTION)?,
            })
        })
        .map_err(|error| format!("apply stack worker profile: {error}", error = Chain(&error)))?;
    let workers = &profile.profile().workers;
    let problems = problems(workers, &settings);
    if !problems.is_empty() {
        return Err(format!(
            "apply stack worker profile: validate ChatBotRs worker profile: {}",
            problems.join("; ")
        ));
    }
    Ok(Workers::build(profile, &settings))
}

fn problems(workers: &BTreeMap<String, WorkerProfile>, settings: &Settings) -> Vec<String> {
    let mut problems = shape_problems(workers, &SHAPES);
    problems.extend(
        workers
            .iter()
            .filter(|(id, worker)| id.as_str() != DRAW && !worker.executor.enabled)
            .map(|(id, _)| {
                format!("{id}.executor.enabled must be true; disabled workers are not supported")
            }),
    );
    problems.extend(duration_problems(settings));
    problems.extend(value_problems(settings));
    problems.extend(finalizer_problems(workers, settings));
    if settings.command.stock_timeout_ms < MIN_STOCK_TIMEOUT_MS {
        problems.push(
            "command.stock_timeout_ms must cover the 240000ms Toss request and rendering budget"
                .to_owned(),
        );
    }
    if workers
        .get(COMPACTION)
        .and_then(fixed_attempt)
        .is_some_and(|timeout| timeout < MIN_COMPACTION_ATTEMPT)
    {
        problems.push("compaction.attempt_timeout must be at least 15000ms".to_owned());
    }
    if problems.is_empty() {
        problems.extend(relationship_problems(workers, settings));
    }
    problems.sort();
    problems
}

fn duration_problems(settings: &Settings) -> Vec<String> {
    let (inbox, command) = (&settings.inbox, &settings.command);
    [
        ("webhook_inbox.cleanup_timeout_ms", inbox.cleanup_timeout_ms),
        ("webhook_inbox.poll_interval_ms", inbox.poll_interval_ms),
        (
            "webhook_inbox.processing_lease_ms",
            inbox.processing_lease_ms,
        ),
        (
            "webhook_inbox.retry_base_delay_ms",
            inbox.retry_base_delay_ms,
        ),
        ("webhook_inbox.prune_interval_ms", inbox.prune_interval_ms),
        ("webhook_inbox.admit_timeout_ms", inbox.admit_timeout_ms),
        ("webhook_inbox.dedup_ttl_ms", inbox.dedup_ttl_ms),
        ("webhook_inbox.dedup_timeout_ms", inbox.dedup_timeout_ms),
        (
            "webhook_inbox.shutdown_timeout_ms",
            inbox.shutdown_timeout_ms,
        ),
        ("command.ask_timeout_ms", command.ask_timeout_ms),
        ("command.image_timeout_ms", command.image_timeout_ms),
        ("command.stock_timeout_ms", command.stock_timeout_ms),
        ("command.cleanup_timeout_ms", command.cleanup_timeout_ms),
        ("draw.cleanup_timeout_ms", settings.draw.cleanup_timeout_ms),
        ("draw.cleanup_reserve_ms", settings.draw.cleanup_reserve_ms),
        (
            "summary.cleanup_timeout_ms",
            settings.summary.cleanup_timeout_ms,
        ),
        (
            "compaction.cleanup_timeout_ms",
            settings.compaction.cleanup_timeout_ms,
        ),
    ]
    .into_iter()
    .filter(|(_, value)| !(1..=MAX_FIXED_MS).contains(value))
    .map(|(field, _)| format!("{field} must be in 1..{MAX_FIXED_MS}"))
    .collect()
}

fn value_problems(settings: &Settings) -> Vec<String> {
    let inbox = &settings.inbox;
    let min_retention = millis_i64(iris_client::REPLY_ADMISSION_RETENTION) + 1;
    let mut problems: Vec<String> = [
        ("webhook_inbox.prefetch_capacity", inbox.prefetch_capacity),
        ("webhook_inbox.claim_batch_size", inbox.claim_batch_size),
        ("webhook_inbox.max_attempts", inbox.max_attempts),
        ("webhook_inbox.prune_batch_size", inbox.prune_batch_size),
        ("webhook_inbox.prune_max_batches", inbox.prune_max_batches),
        ("webhook_inbox.max_body_bytes", inbox.max_body_bytes),
    ]
    .into_iter()
    .filter(|(_, value)| *value < 1)
    .map(|(field, _)| format!("{field} must be positive"))
    .collect();
    let checks = [
        (
            (min_retention..=MAX_TERMINAL_RETENTION_MS).contains(&inbox.terminal_retention_ms),
            format!(
                "webhook_inbox.terminal_retention_ms must be in {min_retention}..{MAX_TERMINAL_RETENTION_MS}"
            ),
        ),
        (
            settings.draw.cleanup_timeout_ms >= millis_i64(QUOTA_RELEASE_TIMEOUT),
            "draw.cleanup_timeout_ms must cover the quota release timeout".to_owned(),
        ),
        (
            settings
                .draw
                .primary_timeout_ms
                .is_some_and(|value| value >= 0),
            "draw.primary_timeout_ms must be present and non-negative".to_owned(),
        ),
        (
            inbox.prefetch_capacity <= max_items(),
            "webhook_inbox.prefetch_capacity exceeds queue capacity limit".to_owned(),
        ),
    ];
    problems.extend(
        checks
            .into_iter()
            .filter(|(ok, _)| !ok)
            .map(|(_, message)| message),
    );
    problems
}

fn finalizer_problems(
    workers: &BTreeMap<String, WorkerProfile>,
    settings: &Settings,
) -> Vec<String> {
    [
        (WEBHOOK_INBOX, settings.inbox.finalize_concurrency),
        (COMMAND, settings.command.finalize_concurrency),
        (DRAW, settings.draw.finalize_concurrency),
        (SUMMARY, settings.summary.finalize_concurrency),
        (COMPACTION, settings.compaction.finalize_concurrency),
    ]
    .into_iter()
    .filter(|(id, concurrency)| {
        let capacity = workers.get(*id).map_or(0, |worker| {
            finalizer_capacity(id, worker, settings.inbox.prefetch_capacity)
        });
        let max_workers = i64::try_from(MAX_CONFIGURED_WORKERS).unwrap_or(i64::MAX);
        !(1..=max_workers).contains(concurrency)
            || capacity < *concurrency
            || capacity > max_items()
    })
    .map(|(id, _)| format!("{id} finalizer bounds are invalid"))
    .collect()
}

fn relationship_problems(
    workers: &BTreeMap<String, WorkerProfile>,
    settings: &Settings,
) -> Vec<String> {
    let inbox = &settings.inbox;
    let inbox_workers = workers
        .get(WEBHOOK_INBOX)
        .map_or(0, |worker| as_i64(worker.executor.configured_workers));
    let checks = [
        (
            inbox.claim_batch_size <= inbox_workers
                && inbox.prefetch_capacity >= inbox.claim_batch_size,
            "webhook_inbox claim/prefetch relationship is invalid",
        ),
        (
            inbox.dedup_ttl_ms > IRIS_MAX_DELIVERY_HORIZON_MS,
            "webhook_inbox.dedup_ttl_ms must outlive Iris maximum delivery horizon",
        ),
        (
            inbox.processing_lease_ms > processing_envelope_ms(workers, settings),
            "webhook_inbox.processing_lease_ms must exceed the longest queue plus attempt plus cleanup envelope",
        ),
    ];
    checks
        .into_iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, message)| message.to_owned())
        .collect()
}

fn attempt_ms(workers: &BTreeMap<String, WorkerProfile>, id: &str) -> i64 {
    workers.get(id).map_or(0, |worker| {
        fixed_ms(worker.executor.attempt_timeout.fixed_duration())
    })
}

fn processing_envelope_ms(workers: &BTreeMap<String, WorkerProfile>, settings: &Settings) -> i64 {
    let inbox_cleanup = settings.inbox.cleanup_timeout_ms;
    let stage = |id: &str, attempt_ms: i64, cleanup_ms: i64, concurrency: i64| {
        workers.get(id).map_or(0, |worker| {
            let capacity = finalizer_capacity(id, worker, settings.inbox.prefetch_capacity);
            fixed_ms(worker.queue.max_age.fixed_duration())
                + attempt_ms
                + finalizer_envelope_ms(cleanup_ms, capacity, concurrency)
        })
    };
    let inbox_run = workers.get(WEBHOOK_INBOX).map_or(0, |worker| {
        fixed_ms(worker.queue.max_age.fixed_duration())
            + fixed_ms(worker.executor.attempt_timeout.fixed_duration())
            + inbox_cleanup
    });
    let inbox_finalize = workers.get(WEBHOOK_INBOX).map_or(0, |worker| {
        let capacity = finalizer_capacity(WEBHOOK_INBOX, worker, settings.inbox.prefetch_capacity);
        finalizer_envelope_ms(inbox_cleanup, capacity, settings.inbox.finalize_concurrency)
    });
    let command = &settings.command;
    let command_attempt = command
        .ask_timeout_ms
        .max(command.image_timeout_ms)
        .max(command.stock_timeout_ms);
    let children = [
        inbox_finalize,
        stage(
            COMMAND,
            command_attempt,
            command.cleanup_timeout_ms + inbox_cleanup,
            command.finalize_concurrency,
        ),
        stage(
            DRAW,
            attempt_ms(workers, DRAW),
            settings.draw.cleanup_timeout_ms + inbox_cleanup,
            settings.draw.finalize_concurrency,
        ),
        stage(
            SUMMARY,
            attempt_ms(workers, SUMMARY),
            settings.summary.cleanup_timeout_ms + inbox_cleanup,
            settings.summary.finalize_concurrency,
        ),
    ];
    let longest = children.into_iter().max().unwrap_or(0);
    (MAX_FIXED_MS + 1).min(inbox_run + longest + inbox_cleanup)
}

const fn finalizer_envelope_ms(timeout_ms: i64, capacity: i64, concurrency: i64) -> i64 {
    const REJECTED: i64 = MAX_FIXED_MS + 1;
    if concurrency < 1 || capacity < concurrency || timeout_ms < 1 {
        return 0;
    }
    let batches = 1 + (capacity - 1) / concurrency;
    if batches > REJECTED / timeout_ms {
        REJECTED
    } else {
        batches * timeout_ms
    }
}

fn finalizer_capacity(id: &str, worker: &WorkerProfile, prefetch_capacity: i64) -> i64 {
    let queue = if id == WEBHOOK_INBOX {
        Some(prefetch_capacity)
    } else {
        worker.queue.capacity.items().map(as_i64)
    };
    queue.map_or(0, |queue| {
        queue.saturating_add(as_i64(worker.executor.configured_workers))
    })
}

const fn fixed_attempt(worker: &WorkerProfile) -> Option<Duration> {
    worker.executor.attempt_timeout.fixed_duration()
}

fn fixed_ms(duration: Option<Duration>) -> i64 {
    duration.map_or(0, millis_i64)
}

fn millis_i64(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn as_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn max_items() -> i64 {
    as_i64(MAX_QUEUE_CAPACITY_ITEMS)
}

fn millis(value: i64) -> Duration {
    u64::try_from(value).map_or(Duration::ZERO, Duration::from_millis)
}

fn count(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

impl Workers {
    fn build(profile: &LoadedProfile, settings: &Settings) -> Self {
        let workers = &profile.profile().workers;
        let draw = &settings.draw;
        Self {
            profile: profile.clone(),
            inbox: Inbox::build(&workers[WEBHOOK_INBOX], &settings.inbox),
            command: Command::build(
                &workers[COMMAND],
                &settings.command,
                settings.inbox.prefetch_capacity,
            ),
            draw: Draw {
                enabled: workers[DRAW].executor.enabled,
                pool: Pool::build(
                    DRAW,
                    &workers[DRAW],
                    draw.cleanup_timeout_ms,
                    draw.finalize_concurrency,
                ),
                primary_timeout: millis(draw.primary_timeout_ms.unwrap_or(0)),
                cleanup_reserve: millis(draw.cleanup_reserve_ms),
            },
            summary: Pool::build(
                SUMMARY,
                &workers[SUMMARY],
                settings.summary.cleanup_timeout_ms,
                settings.summary.finalize_concurrency,
            ),
            compaction: Pool::build(
                COMPACTION,
                &workers[COMPACTION],
                settings.compaction.cleanup_timeout_ms,
                settings.compaction.finalize_concurrency,
            ),
            shutdown_timeout: millis(settings.inbox.shutdown_timeout_ms),
        }
    }
}

impl Pool {
    fn build(id: &str, worker: &WorkerProfile, cleanup_ms: i64, concurrency: i64) -> Self {
        Self {
            workers: worker.executor.configured_workers,
            queue_capacity: worker.queue.capacity.items().unwrap_or(0),
            attempt_timeout: fixed_attempt(worker).unwrap_or(Duration::ZERO),
            max_queue_age: worker
                .queue
                .max_age
                .fixed_duration()
                .unwrap_or(Duration::ZERO),
            cleanup_timeout: millis(cleanup_ms),
            finalize_concurrency: count(concurrency),
            finalize_capacity: count(finalizer_capacity(id, worker, 0)),
        }
    }
}

impl Command {
    fn build(worker: &WorkerProfile, settings: &CommandSettings, prefetch_capacity: i64) -> Self {
        let pool = Pool::build(
            COMMAND,
            worker,
            settings.cleanup_timeout_ms,
            settings.finalize_concurrency,
        );
        Self {
            workers: pool.workers,
            queue_capacity: pool.queue_capacity,
            max_queue_age: pool.max_queue_age,
            ask_timeout: millis(settings.ask_timeout_ms),
            image_timeout: millis(settings.image_timeout_ms),
            stock_timeout: millis(settings.stock_timeout_ms),
            cleanup_timeout: pool.cleanup_timeout,
            finalize_concurrency: pool.finalize_concurrency,
            finalize_capacity: count(finalizer_capacity(COMMAND, worker, prefetch_capacity)),
        }
    }
}

impl Inbox {
    fn build(worker: &WorkerProfile, settings: &InboxSettings) -> Self {
        Self {
            workers: worker.executor.configured_workers,
            prefetch_capacity: count(settings.prefetch_capacity),
            attempt_timeout: fixed_attempt(worker).unwrap_or(Duration::ZERO),
            max_queue_age: worker
                .queue
                .max_age
                .fixed_duration()
                .unwrap_or(Duration::ZERO),
            cleanup_timeout: millis(settings.cleanup_timeout_ms),
            finalize_concurrency: count(settings.finalize_concurrency),
            finalize_capacity: count(finalizer_capacity(
                WEBHOOK_INBOX,
                worker,
                settings.prefetch_capacity,
            )),
            poll_interval: millis(settings.poll_interval_ms),
            claim_batch_size: count(settings.claim_batch_size),
            processing_lease: millis(settings.processing_lease_ms),
            retry_base_delay: millis(settings.retry_base_delay_ms),
            max_attempts: u32::try_from(settings.max_attempts).unwrap_or(u32::MAX),
            terminal_retention: millis(settings.terminal_retention_ms),
            prune_interval: millis(settings.prune_interval_ms),
            prune_batch_size: count(settings.prune_batch_size),
            prune_max_batches: count(settings.prune_max_batches),
            admit_timeout: millis(settings.admit_timeout_ms),
            dedup_ttl: millis(settings.dedup_ttl_ms),
            dedup_timeout: millis(settings.dedup_timeout_ms),
            max_body_bytes: u64::try_from(settings.max_body_bytes).unwrap_or(0),
        }
    }
}
