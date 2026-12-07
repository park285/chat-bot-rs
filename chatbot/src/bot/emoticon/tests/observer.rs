use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use sqlitedb::WriteOptions;

use super::support::{Recorder, sample_pack, sync_fixture_pack};
use crate::bot::emoticon::{Settings, Store};
use crate::storage::statedb::StateDb;
use crate::tests::support::TempState;

const GOLDEN: &str = include_str!("../testdata/observer.jsonl");

#[derive(Deserialize)]
struct Case {
    name: String,
    max_bytes: usize,
    max_entries: usize,
    ops: Vec<String>,
    results: Vec<Value>,
    lookups: BTreeMap<String, usize>,
    outcomes: BTreeMap<String, usize>,
    evictions: BTreeMap<String, usize>,
    state: (usize, usize),
}

struct Run<'a> {
    store: Store,
    db: &'a StateDb,
}

impl Run<'_> {
    async fn apply(&self, op: &str) -> Value {
        let mut fields = op.splitn(3, ' ');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("warm"), ..) => {
                let deadline = Instant::now() + Duration::from_secs(30);
                self.store
                    .warm("packcon", &AtomicBool::new(false), deadline)
                    .await
                    .map_or_else(|_| json!("err"), |warmed| json!(warmed))
            }
            (Some("select"), Some(room), query) => match self
                .store
                .prepare("packcon", query.unwrap_or_default())
                .await
            {
                Ok(selection) => self
                    .store
                    .select(&selection, room)
                    .await
                    .map_or_else(|_| json!("err"), |image| json!(&*image.file)),
                Err(_) => json!("err"),
            },
            (Some("touch"), ..) => {
                self.db
                    .write(WriteOptions::default(), |tx| {
                        tx.execute(
                            "UPDATE emoticon_packs SET revision = revision + 1 WHERE name = 'packcon'",
                            [],
                        )
                    })
                    .await
                    .expect("bump revision");
                Value::Null
            }
            _ => panic!("unknown op {op}"),
        }
    }
}

impl Case {
    fn settings(&self) -> Settings {
        let defaults = Settings::default();
        Settings {
            max_cache_bytes: if self.max_bytes == 0 {
                defaults.max_cache_bytes
            } else {
                self.max_bytes
            },
            max_cache_entries: if self.max_entries == 0 {
                defaults.max_cache_entries
            } else {
                self.max_entries
            },
            ..defaults
        }
    }

    async fn mismatch(&self, state: &TempState) -> Option<String> {
        let _ = crate::bot::emoticon::delete_pack(&state.db, "packcon")
            .await
            .expect("reset pack");
        sync_fixture_pack(&state.db, &sample_pack()).await;
        let recorder = Arc::new(Recorder::default());
        let store = Store::new(
            Arc::clone(&state.db),
            self.settings(),
            Some(recorder.clone()),
        )
        .with_picker(|len| len / 2);
        let run = Run {
            store,
            db: &state.db,
        };
        let mut results = Vec::with_capacity(self.ops.len());
        for op in &self.ops {
            results.push(run.apply(op).await);
        }
        let seen = recorder.take();
        let evictions: BTreeMap<String, usize> = seen
            .evictions
            .into_iter()
            .map(|(reason, count)| (reason.to_owned(), count))
            .collect();
        let actual = (results, seen.lookups, seen.outcomes, evictions, seen.state);
        let expected = (
            self.results.clone(),
            self.lookups.clone(),
            self.outcomes.clone(),
            self.evictions.clone(),
            self.state,
        );
        (actual != expected).then(|| format!("{}: {actual:?} != {expected:?}", self.name))
    }
}

#[tokio::test]
async fn store_operations_report_the_recorded_cache_observations() {
    let state = TempState::open().await;
    let cases: Vec<Case> = GOLDEN
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden row"))
        .collect();
    let mut failures = Vec::new();
    for case in &cases {
        if let Some(failure) = case.mismatch(&state).await {
            failures.push(failure);
        }
    }
    state.close().await;
    assert!(cases.len() >= 20, "{}", cases.len());
    assert_eq!(failures, Vec::<String>::new());
}
