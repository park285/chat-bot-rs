pub mod logs;
pub mod valkey;

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chatbot_platform::promptguard::{BlockingGuard, Config, Guard, OnEvaluation};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{self, params_from_iter, types::Value};
use tempfile::TempDir;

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
