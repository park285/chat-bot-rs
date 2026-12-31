use std::pin::{Pin, pin};
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crate::{CloseError, Repository, Writer};
use chatbot_observability::analytics::{Observation, Provider, Recorder};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;
use tokio::runtime::Builder;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{GENERATION, LUNA, observation, scalar};

const ROWS_SQL: &str = "SELECT count(*) FROM admin_ai_observations";

struct Fixture {
    state: TempState,
    repository: Arc<Repository>,
    writer: Writer,
}

impl Fixture {
    async fn open() -> Self {
        let state = TempState::open().await;
        let repository = Arc::new(Repository::new(Arc::clone(&state.db)));
        let writer = Writer::start(Arc::clone(&repository));
        Self {
            state,
            repository,
            writer,
        }
    }

    fn record(&self, count: usize) {
        for _ in 0..count {
            self.writer.record(valid());
        }
    }

    async fn hold_batch(&self) -> (mpsc::Sender<()>, JoinHandle<()>) {
        let held = hold(&self.state.db).await;
        tokio::time::pause();
        self.record(1);
        self.writer
            .record(Observation::start(Provider::OpenAi, LUNA, "", GENERATION));
        while self.errors() == 0 {
            tokio::task::yield_now().await;
        }
        self.record(5);
        assert_eq!(self.errors(), 1);
        held
    }

    async fn rows(&self) -> i64 {
        scalar(&self.state.db, ROWS_SQL, Vec::new()).await
    }

    fn errors(&self) -> u64 {
        self.repository.recording_errors()
    }

    async fn close(self) {
        self.state.close().await;
    }
}

fn valid() -> Observation {
    observation(Provider::OpenAi, LUNA, "", 0)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn assert_pending(close: Pin<&mut impl Future<Output = Result<(), CloseError>>>) {
    assert_eq!(
        close.poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    );
}

async fn hold(db: &Arc<StateDb>) -> (mpsc::Sender<()>, JoinHandle<()>) {
    let (release, wait) = mpsc::channel::<()>();
    let (held, entered) = oneshot::channel::<()>();
    let db = Arc::clone(db);
    let done = tokio::spawn(async move {
        db.write(WriteOptions::default(), move |_| {
            held.send(()).ok();
            wait.recv().ok();
            Ok::<(), sqlitedb::rusqlite::Error>(())
        })
        .await
        .expect("hold writer");
    });
    entered.await.expect("writer held");
    (release, done)
}

#[tokio::test]
async fn recorded_observations_are_persisted_before_close_returns() {
    let fixture = Fixture::open().await;
    fixture.record(3);
    assert_eq!(fixture.writer.close(soon()).await, Ok(()));
    assert_eq!(fixture.rows().await, 3);
    assert_eq!(fixture.errors(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn invalid_and_late_observations_are_counted_without_rows() {
    let fixture = Fixture::open().await;
    fixture
        .writer
        .record(Observation::start(Provider::OpenAi, LUNA, "", GENERATION));
    assert_eq!(fixture.writer.close(soon()).await, Ok(()));
    fixture.record(1);
    assert_eq!(fixture.writer.close(soon()).await, Ok(()));
    assert_eq!(fixture.rows().await, 0);
    assert_eq!(fixture.errors(), 2);
    fixture.close().await;
}

#[tokio::test]
async fn a_full_queue_counts_each_rejected_observation() {
    let fixture = Fixture::open().await;
    let (release, held) = hold(&fixture.state.db).await;
    fixture.record(300);
    assert_eq!(fixture.errors(), 44);
    release.send(()).ok();
    held.await.expect("release writer");
    assert_eq!(fixture.writer.close(soon()).await, Ok(()));
    let rows = fixture.rows().await;
    let errors = fixture.errors();
    assert!(errors >= 44, "errors={errors}");
    assert_eq!(u64::try_from(rows).expect("row count") + errors, 300);
    fixture.close().await;
}

#[tokio::test]
async fn a_timed_out_contender_and_dropped_owner_leave_the_queue_draining() {
    let fixture = Fixture::open().await;
    let (release, held) = fixture.hold_batch().await;
    {
        let mut owner = pin!(fixture.writer.close(soon()));
        assert_pending(owner.as_mut());
        fixture.record(1);
        assert_eq!(fixture.errors(), 2);
        let deadline = Instant::now() + Duration::from_millis(1);
        let mut contender = pin!(fixture.writer.close(deadline));
        assert_pending(contender.as_mut());
        tokio::time::advance(Duration::from_millis(2)).await;
        assert_eq!(contender.await, Err(CloseError::Expired));
    }
    {
        let mut successor = pin!(fixture.writer.close(soon()));
        assert_pending(successor.as_mut());
        fixture.record(1);
        assert_eq!(fixture.errors(), 3);
        tokio::time::resume();
        release.send(()).expect("release SQLite");
        assert_eq!(successor.await, Ok(()));
    }
    held.await.expect("release writer");
    assert_eq!(fixture.rows().await, 6);
    assert_eq!(fixture.errors(), 3);
    fixture.close().await;
}

#[tokio::test]
async fn closing_past_the_deadline_counts_every_unwritten_observation() {
    let fixture = Fixture::open().await;
    let (release, held) = fixture.hold_batch().await;
    {
        let deadline = Instant::now() + Duration::from_millis(1);
        let mut owner = pin!(fixture.writer.close(deadline));
        assert_pending(owner.as_mut());
        tokio::time::advance(Duration::from_millis(2)).await;
        tokio::time::sleep_until(deadline).await;
        assert_pending(owner.as_mut());
    }
    {
        let mut successor = pin!(fixture.writer.close(soon()));
        assert_pending(successor.as_mut());
        tokio::time::resume();
        release.send(()).expect("release SQLite");
        assert_eq!(successor.await, Err(CloseError::Expired));
    }
    held.await.expect("release writer");
    assert_eq!(fixture.writer.close(soon()).await, Ok(()));
    assert_eq!(fixture.rows().await, 1);
    assert_eq!(fixture.errors(), 6);
    fixture.close().await;
}

async fn canceled_writer(repository: Arc<Repository>) -> Writer {
    tokio::task::spawn_blocking(move || {
        let runtime = Builder::new_current_thread()
            .build()
            .expect("writer runtime");
        let _entered = runtime.enter();
        let writer = Writer::start(repository);
        writer.record(valid());
        writer
    })
    .await
    .expect("shut down writer runtime")
}

#[tokio::test]
async fn runtime_shutdown_reports_writer_cancellation_once() {
    let state = TempState::open().await;
    let repository = Arc::new(Repository::new(Arc::clone(&state.db)));
    let writer = canceled_writer(Arc::clone(&repository)).await;
    assert_eq!(writer.close(soon()).await, Err(CloseError::Canceled));
    assert_eq!(writer.close(soon()).await, Ok(()));
    assert_eq!(repository.recording_errors(), 1);
    state.close().await;
}

#[tokio::test]
async fn canceled_sqlite_admission_counts_only_unconfirmed_rows_once() {
    let state = TempState::open().await;
    let repository = Repository::new(Arc::clone(&state.db));
    let (release, held) = hold(&state.db).await;
    {
        let invalid = Observation::start(Provider::OpenAi, LUNA, "", GENERATION);
        let mut write = pin!(repository.persist_batch(vec![valid(), invalid, valid()], soon()));
        assert!(
            write
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(repository.recording_errors(), 1);
    }
    assert_eq!(repository.recording_errors(), 3);
    release.send(()).expect("release");
    held.await.expect("release writer");
    assert_eq!(scalar::<i64>(&state.db, ROWS_SQL, Vec::new()).await, 0);
    state.close().await;
}
