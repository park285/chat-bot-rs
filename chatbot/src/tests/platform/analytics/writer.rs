use std::sync::{Arc, mpsc};
use std::time::Duration;

use chatbot_platform::analytics::{
    CloseError, Observation, Provider, Recorder, Repository, Writer,
};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;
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
async fn closing_past_the_deadline_counts_every_unwritten_observation() {
    let fixture = Fixture::open().await;
    let (release, held) = hold(&fixture.state.db).await;
    fixture.record(10);
    tokio::task::yield_now().await;
    fixture.record(5);
    let releaser = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        release.send(()).ok();
    });
    let closed = fixture
        .writer
        .close(Instant::now() + Duration::from_millis(30))
        .await;
    assert_eq!(closed, Err(CloseError::Expired));
    releaser.await.expect("releaser");
    held.await.expect("release writer");
    let rows = fixture.rows().await;
    let errors = fixture.errors();
    assert!(errors >= 5, "errors={errors}");
    assert_eq!(u64::try_from(rows).expect("row count") + errors, 15);
    fixture.close().await;
}
