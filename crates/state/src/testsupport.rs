pub mod logs;
pub mod valkey;

use std::future::ready;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chatbot_guard::promptguard::{
    BlockingGuard, Config, Enforcement, EvaluationEvent, Guard, OnEvaluation, Source,
};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{self, params_from_iter, types::Value};
use tempfile::TempDir;
use tokio::sync::Notify;

use crate::storage::statedb::{self, StateDb};

pub struct TempState {
    pub db: Arc<StateDb>,
    path: PathBuf,
    _directory: TempDir,
}

impl TempState {
    pub async fn open() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("state").join("chatbot.db");
        let db = Arc::new(
            statedb::open(path.clone())
                .await
                .expect("open state database"),
        );
        Self {
            db,
            path,
            _directory: directory,
        }
    }

    pub async fn reopen(&self) -> StateDb {
        statedb::open(self.path.clone())
            .await
            .expect("reopen state database")
    }

    pub async fn exec(&self, statement: &str, args: Vec<Value>) -> Result<usize, rusqlite::Error> {
        let statement = statement.to_owned();
        self.db
            .write(WriteOptions::default(), move |tx| {
                tx.execute(&statement, params_from_iter(args))
            })
            .await
            .map_err(|error| match error {
                sqlitedb::WriteError::Aborted(source) => source,
                other => panic!("state write did not run the statement: {other}"),
            })
    }

    pub async fn hold_writer(&self) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (started, holding) = tokio::sync::oneshot::channel();
        let db = Arc::clone(&self.db);
        tokio::spawn(async move {
            db.write(WriteOptions::default(), move |_| {
                started.send(()).expect("report held writer");
                held.recv().map_err(|_| "release dropped")
            })
            .await
            .expect("held write commits");
        });
        holding.await.expect("writer is held");
        release
    }

    pub async fn close(self) {
        self.db.close().await.expect("close state database");
    }
}

pub fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

pub const fn guard_config() -> Config {
    Config {
        enabled: false,
        rulepacks_dir: String::new(),
        use_embedded_defaults: false,
        cache_max_size: 0,
        cache_ttl: Duration::ZERO,
        max_input_bytes: 0,
        on_evaluation: None,
    }
}

pub fn guard(enabled: bool, on_evaluation: Option<OnEvaluation>) -> BlockingGuard {
    let guard = Guard::new(Config {
        enabled,
        use_embedded_defaults: enabled,
        on_evaluation,
        ..guard_config()
    })
    .expect("build prompt guard");
    BlockingGuard::new(Arc::new(guard), NonZeroUsize::MIN, Duration::from_secs(5))
}

pub async fn sources_checked_beside_a_waiting_check<F: Future>(
    work: impl FnOnce(BlockingGuard) -> F,
) -> (F::Output, Vec<Source>) {
    let sources = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(Notify::new());
    let (release, hold) = std::sync::mpsc::channel();
    let observer = {
        let (sources, entered) = (Arc::clone(&sources), Arc::clone(&entered));
        let hold = Mutex::new(Some(hold));
        move |event: &EvaluationEvent| {
            sources.lock().expect("sources").push(event.source);
            if event.source != Source::SessionContext {
                return;
            }
            let first = hold.lock().expect("hold").take();
            if let Some(hold) = first {
                entered.notify_one();
                hold.recv_timeout(Duration::from_secs(5)).expect("release");
            }
        }
    };
    let guard = guard(true, Some(Arc::new(observer)));
    let waiting = guard.clone();
    let compete = async {
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("history check starts");
        let mut check =
            pin!(waiting.check("안녕".to_owned(), Source::ChatLog, Enforcement::Observe));
        tokio::select! {
            biased;
            _ = &mut check => unreachable!("the history check holds the only permit"),
            () = ready(()) => {}
        }
        release.send(()).expect("history check is held");
        check.await.expect("waiting check");
    };
    let (output, ()) = tokio::join!(work(guard), compete);
    let sources = sources.lock().expect("sources").clone();
    (output, sources)
}
