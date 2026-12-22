use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use crate::analytics::{
    Aggregate, Millis, Observation, Outcome, Provider, ReadError, Repository, Usage, Window,
};
use chatbot_state::storage::statedb::{StateDb, options, unix_ms};
use chatbot_state::testsupport::{TempState, text};
use sqlitedb::rusqlite::types::Value;
use tokio::task::JoinHandle;

use super::{DAY_MS, GLOBAL, HOUR_MS, MINUTE_MS, deadline, insert_raw, persist, reported, scalar};

const COUNT_SQL: &str = "SELECT count(*) FROM admin_ai_observations";
const EXPIRED_SQL: &str = "SELECT count(*) || ':' || ifnull(min(id), '') FROM admin_ai_observations WHERE started_at < ?1";

fn at(now: SystemTime, ago_ms: u64) -> SystemTime {
    now - Duration::from_millis(ago_ms)
}

async fn seed_coverage(repo: &Repository, now: SystemTime) -> Observation {
    let mut first = None;
    for index in 0..20_u64 {
        let mut observation =
            Observation::start(Provider::Vertex, "gemini-3.8-flash", GLOBAL, "generation");
        observation.started_at = at(now, 3_600_000);
        observation.duration = Duration::from_millis(index + 1);
        observation.outcome = Some(if index == 0 {
            Outcome::Failed
        } else {
            Outcome::Succeeded
        });
        observation.usage = Usage {
            reasoning_output: 20,
            ..reported(1000, 200, 100)
        };
        first.get_or_insert_with(|| observation.clone());
        persist(repo, observation).await;
    }
    let first = first.expect("first observation");
    persist(repo, first.clone()).await;
    let mut unknown = Observation::start(
        Provider::AnthropicCompatible,
        "gpt-image-2",
        "",
        "image_edit",
    );
    unknown.started_at = at(now, 7_200_000);
    unknown.duration = Duration::from_millis(1);
    unknown.outcome = Some(Outcome::Canceled);
    persist(repo, unknown).await;
    let mut request = Observation::start(Provider::Chatbot, "webhook", "", "request");
    request.started_at = at(now, 60_000);
    request.duration = Duration::from_secs(2);
    request.outcome = Some(Outcome::Unknown);
    persist(repo, request).await;
    first
}

#[tokio::test]
async fn empty_store_reads_as_an_empty_window() {
    let state = TempState::open().await;
    let repo = Repository::new(Arc::clone(&state.db));
    let empty = repo.read(Window::Day).await.expect("read empty");
    assert_eq!(
        (empty.aggregate.calls.count, empty.available_since),
        (0, None)
    );
    assert_eq!(
        (empty.aggregate.series.len(), empty.aggregate.calls.p95_ms),
        (0, None)
    );
    assert_eq!(
        (empty.status, empty.coverage, empty.bucket_seconds),
        ("ok", "recorded_calls", 300)
    );
    assert_eq!(empty.to - empty.from, Window::Day.span_ms());
    state.close().await;
}

fn assert_coverage(aggregate: &Aggregate) {
    let (calls, requests) = (&aggregate.calls, &aggregate.requests);
    assert_eq!(
        (
            calls.count,
            calls.failed,
            calls.canceled,
            calls.usage_reported,
            calls.input_tokens
        ),
        (21, 1, 1, 20, 20_000)
    );
    assert_eq!(
        (requests.count, requests.unknown, aggregate.series.len()),
        (1, 1, 2)
    );
    assert_eq!(calls.p95_ms, Some(Millis(19.0)));
    assert!(calls.average_ms.is_some() && calls.estimated_cost_usd.is_some());
    assert_eq!((aggregate.groups.len(), calls.cost_complete), (2, 20));
}

#[tokio::test]
async fn aggregation_persistence_coverage_and_retention() {
    let state = TempState::open().await;
    let now = SystemTime::now();
    let first = seed_coverage(&Repository::new(Arc::clone(&state.db)), now).await;
    let repo = Repository::new(Arc::clone(&state.db));
    assert_coverage(
        &repo
            .read_at(Window::Day, now)
            .await
            .expect("read")
            .aggregate,
    );
    let (week, again) = tokio::join!(repo.read(Window::Week), repo.read(Window::Week));
    assert_eq!(
        week.expect("week").aggregate,
        again.expect("week again").aggregate
    );
    let mut old = first;
    old.id = Observation::start(Provider::Chatbot, "m", "", "request").id;
    old.started_at = at(now, 31 * 86_400_000);
    persist(&repo, old).await;
    repo.prune().await.expect("prune");
    assert_eq!(scalar::<i64>(&state.db, COUNT_SQL, Vec::new()).await, 22);
    state
        .exec("ALTER TABLE admin_ai_observations RENAME COLUMN search_requests TO retired_search_requests", Vec::new())
        .await
        .expect("break schema");
    let broken = repo
        .read_at(Window::Day, now)
        .await
        .expect_err("invalid schema");
    assert!(
        broken.to_string().contains("read admin analytics"),
        "{broken}"
    );
    state.close().await;
}

#[tokio::test]
async fn prune_deletes_one_oldest_batch() {
    let state = TempState::open().await;
    let now_ms = unix_ms(SystemTime::now());
    let seeded = "WITH RECURSIVE seeded(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seeded WHERE n < 1500)
INSERT INTO admin_ai_observations (id, provider, model, operation, started_at, duration_ms, outcome, usage_reported, input_tokens, output_tokens, cached_input_tokens, cache_write_tokens, reasoning_output_tokens, estimated_cost_nanousd, cost_complete, price_version, search_requests)
SELECT printf('00000000-0000-4000-8000-%012d', n), 'p', 'm', 'o', ?1 + n * 1000, 1, 'succeeded', 0, 0, 0, 0, 0, 0, NULL, 0, 'v', 0 FROM seeded";
    state
        .exec(seeded, vec![Value::Integer(now_ms - 32 * DAY_MS)])
        .await
        .expect("seed expired");
    for (index, started_ms) in [now_ms - 29 * DAY_MS, now_ms - HOUR_MS, now_ms]
        .into_iter()
        .enumerate()
    {
        let id = format!("00000000-0000-4000-9000-{index:012}");
        let recent = "INSERT INTO admin_ai_observations (id, provider, model, operation, started_at, duration_ms, outcome, usage_reported, input_tokens, output_tokens, cached_input_tokens, cache_write_tokens, reasoning_output_tokens, estimated_cost_nanousd, cost_complete, price_version, search_requests) VALUES (?1, 'p', 'm', 'o', ?2, 1, 'succeeded', 0, 0, 0, 0, 0, 0, NULL, 0, 'v', 0)";
        state
            .exec(recent, vec![text(&id), Value::Integer(started_ms)])
            .await
            .expect("seed recent");
    }
    let repo = Repository::new(Arc::clone(&state.db));
    let cutoff = vec![Value::Integer(now_ms - 30 * DAY_MS)];
    repo.prune().await.expect("first prune");
    let remaining: String = scalar(&state.db, EXPIRED_SQL, cutoff.clone()).await;
    assert_eq!(remaining, "500:00000000-0000-4000-8000-000000001001");
    repo.prune().await.expect("second prune");
    assert_eq!(scalar::<String>(&state.db, EXPIRED_SQL, cutoff).await, "0:");
    assert_eq!(scalar::<i64>(&state.db, COUNT_SQL, Vec::new()).await, 3);
    state.close().await;
}

fn succeeded_request() -> Observation {
    let mut observation = Observation::start(Provider::Chatbot, "webhook", "", "request");
    observation.outcome = Some(Outcome::Succeeded);
    observation
}

#[tokio::test]
async fn uppercase_ids_are_stored_unchanged() {
    let state = TempState::open().await;
    let repo = Repository::new(Arc::clone(&state.db));
    let mut upper = succeeded_request();
    upper.id = upper.id.to_uppercase();
    let stored_id = upper.id.clone();
    persist(&repo, upper).await;
    let stored: String = scalar(
        &state.db,
        "SELECT id FROM admin_ai_observations",
        Vec::new(),
    )
    .await;
    assert_eq!(stored, stored_id);
    state.close().await;
}

#[tokio::test]
async fn rejected_and_failed_records_are_counted() {
    let state = TempState::open().await;
    let repo = Repository::new(Arc::clone(&state.db));
    let with_id = |id: String| {
        let mut observation = succeeded_request();
        observation.id = id;
        observation
    };
    let mut unfinished = succeeded_request();
    unfinished.outcome = None;
    let id = succeeded_request().id;
    let malformed = [
        "not-a-uuid".to_owned(),
        format!("URN:UUID:{id}"),
        format!("Urn:uuid:{id}"),
    ];
    for (invalid, recorded) in std::iter::once(unfinished)
        .chain(malformed.map(with_id))
        .zip(1..)
    {
        repo.persist_batch(vec![succeeded_request(), invalid], deadline())
            .await;
        let stored: u32 = scalar(&state.db, COUNT_SQL, Vec::new()).await;
        assert_eq!(
            (u64::from(stored), repo.recording_errors()),
            (recorded, recorded)
        );
    }
    for (unstorable, errors) in [format!("{{{id}}}"), format!("urn:uuid:{id}")]
        .into_iter()
        .zip([6, 8])
    {
        repo.persist_batch(vec![succeeded_request(), with_id(unstorable)], deadline())
            .await;
        let stored: u32 = scalar(&state.db, COUNT_SQL, Vec::new()).await;
        assert_eq!((stored, repo.recording_errors()), (4, errors));
    }
    let snapshot = repo.read(Window::Day).await.expect("read");
    assert_eq!((repo.recording_errors(), snapshot.recording_errors), (8, 8));
    repo.count_recording_error();
    assert_eq!(repo.recording_errors(), 9);
    state.close().await;
}

type HeldReader = (mpsc::Sender<()>, JoinHandle<Result<(), sqlitedb::Error>>);

fn hold_reader(db: &Arc<StateDb>, entered: &Arc<AtomicUsize>) -> HeldReader {
    let (release, held) = mpsc::channel::<()>();
    let (db, entered) = (Arc::clone(db), Arc::clone(entered));
    let reader = tokio::spawn(async move {
        db.read(move |_| {
            entered.fetch_add(1, Ordering::AcqRel);
            assert!(held.recv().is_err());
            Ok(())
        })
        .await
    });
    (release, reader)
}

#[tokio::test]
async fn reads_waiting_past_the_deadline_expire() {
    let state = TempState::open().await;
    let repo = Repository::new(Arc::clone(&state.db));
    let readers = options().read_connections;
    let entered = Arc::new(AtomicUsize::new(0));
    let (releases, held): (Vec<_>, Vec<_>) = (0..readers)
        .map(|_| hold_reader(&state.db, &entered))
        .unzip();
    while entered.load(Ordering::Acquire) < readers {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::pause();
    let past_deadline = Duration::from_secs(6);
    let (expired, ()) = tokio::join!(
        tokio::time::timeout(past_deadline, repo.read(Window::Day)),
        tokio::time::advance(past_deadline * 2)
    );
    assert!(
        matches!(expired, Ok(Err(ReadError::Expired))),
        "{expired:?}"
    );
    tokio::time::resume();
    drop(releases);
    for reader in held {
        reader.await.expect("join reader").expect("held reader");
    }
    state.close().await;
}

#[tokio::test]
async fn too_many_groups_exceed_display_limits() {
    let state = TempState::open().await;
    let now_ms = unix_ms(SystemTime::now());
    for index in 0..65 {
        insert_raw(
            &state,
            "openai",
            &format!("model-{index:02}"),
            now_ms - MINUTE_MS,
        )
        .await;
    }
    let repo = Repository::new(Arc::clone(&state.db));
    let limited = repo.read(Window::Day).await;
    assert!(
        matches!(limited, Err(ReadError::DisplayLimits)),
        "{limited:?}"
    );
    state.close().await;
}
