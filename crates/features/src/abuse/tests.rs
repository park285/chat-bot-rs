use std::assert_matches;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_provider::config::GuardEscalation;
use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use tokio::task::JoinSet;

use super::{Error, Outcome, StateTracker, next_mute, prune_expired};

const KEY: &str = "room/user";
const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);

const fn policy(
    window: Duration,
    threshold: u64,
    base_mute: Duration,
    max_mute: Duration,
) -> GuardEscalation {
    GuardEscalation {
        window,
        threshold,
        base_mute,
        max_mute,
    }
}

struct Fixture {
    state: TempState,
    tracker: StateTracker,
}

impl Fixture {
    async fn open(policy: GuardEscalation) -> Self {
        let state = TempState::open().await;
        let tracker = StateTracker::new(Arc::clone(&state.db), policy);
        Self { state, tracker }
    }

    async fn record(&self, key: &str) -> Outcome {
        self.tracker.record(key).await.expect("record violation")
    }

    async fn escalate(&self) -> Outcome {
        let first = self.record(KEY).await;
        if first == Outcome::Counted {
            self.record(KEY).await
        } else {
            first
        }
    }

    async fn exec(&self, sql: &str, args: Vec<Value>) {
        self.state
            .exec(sql, args)
            .await
            .expect("execute test statement");
    }

    async fn query<T>(&self, sql: &'static str, args: Vec<Value>) -> T
    where
        T: sqlitedb::rusqlite::types::FromSql + Send + 'static,
    {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, sqlitedb::rusqlite::params_from_iter(args), |row| {
                        row.get(0)
                    })
                    .map_err(Error::sql("read test value"))
            })
            .await
            .expect("read test value")
    }

    async fn close(self) {
        self.state.close().await;
    }
}

fn now_ms() -> Value {
    Value::Integer(unix_ms(SystemTime::now()))
}

#[tokio::test]
async fn violations_escalate_to_a_mute_at_the_threshold() {
    let fixture = Fixture::open(policy(MINUTE, 3, 5 * MINUTE, HOUR)).await;
    for _ in 0..2 {
        assert_eq!(fixture.record(KEY).await, Outcome::Counted);
    }
    assert_eq!(fixture.record(KEY).await, Outcome::Muted(5 * MINUTE));
    assert!(fixture.tracker.muted(KEY).await.expect("read mute"));
    fixture.close().await;
}

#[tokio::test]
async fn a_second_escalation_doubles_the_mute() {
    let fixture = Fixture::open(policy(MINUTE, 2, 5 * MINUTE, HOUR)).await;
    assert_eq!(fixture.escalate().await, Outcome::Muted(5 * MINUTE));
    fixture
        .exec(
            "UPDATE chatbot_abuse_state SET expires_at = expires_at - 7200000",
            vec![],
        )
        .await;
    assert_eq!(fixture.escalate().await, Outcome::Muted(10 * MINUTE));
    fixture.close().await;
}

#[tokio::test]
async fn keys_are_tracked_separately() {
    let fixture = Fixture::open(policy(MINUTE, 2, 5 * MINUTE, HOUR)).await;
    fixture.record("room/userA").await;
    assert!(
        !fixture
            .tracker
            .muted("room/userB")
            .await
            .expect("read mute")
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_violation_row_without_expiry_gets_a_fixed_window() {
    let fixture = Fixture::open(policy(MINUTE, 10, 5 * MINUTE, HOUR)).await;
    fixture
        .exec(
            "INSERT INTO chatbot_abuse_state (subject, kind, value) VALUES ('room/user', 'vio', 4)",
            vec![],
        )
        .await;
    fixture.record(KEY).await;
    let restored: bool = fixture
        .query(
            "SELECT value = 5 AND expires_at BETWEEN ?1 - 1000 AND ?1 + 60000 FROM chatbot_abuse_state",
            vec![now_ms()],
        )
        .await;
    assert!(restored);
    fixture
        .exec(
            "UPDATE chatbot_abuse_state SET expires_at = expires_at - 30000",
            vec![],
        )
        .await;
    let shortened: i64 = fixture
        .query("SELECT expires_at FROM chatbot_abuse_state", vec![])
        .await;
    fixture.record(KEY).await;
    let after: i64 = fixture
        .query("SELECT expires_at FROM chatbot_abuse_state", vec![])
        .await;
    assert_eq!(after, shortened);
    fixture.close().await;
}

#[tokio::test]
async fn escalation_bounds_the_mute_and_stage_lifetimes() {
    let rules = policy(MINUTE, 1, 20 * MINUTE, 30 * MINUTE);
    let fixture = Fixture::open(rules).await;
    for want in [20 * MINUTE, 30 * MINUTE, 30 * MINUTE] {
        assert_eq!(fixture.record(KEY).await, Outcome::Muted(want));
        let (stage_ttl, mute_ttl, violations): (f64, f64, i64) = (
            fixture.query("SELECT (max(expires_at) FILTER (WHERE kind = 'mc') - ?1) / 1000.0 FROM chatbot_abuse_state", vec![now_ms()]).await,
            fixture.query("SELECT (max(expires_at) FILTER (WHERE kind = 'mute') - ?1) / 1000.0 FROM chatbot_abuse_state", vec![now_ms()]).await,
            fixture.query("SELECT count(*) FILTER (WHERE kind = 'vio') FROM chatbot_abuse_state", vec![]).await,
        );
        assert_eq!(violations, 0);
        assert!(
            mute_ttl > 0.0 && mute_ttl <= want.as_secs_f64(),
            "{mute_ttl}"
        );
        let stage_limit = (4 * rules.max_mute).as_secs_f64();
        assert!(stage_ttl > 0.0 && stage_ttl <= stage_limit, "{stage_ttl}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_violations_keep_the_threshold_and_stage_exact() {
    let fixture = Fixture::open(policy(HOUR, 4, MINUTE, HOUR)).await;
    let mut calls = JoinSet::new();
    for _ in 0..17 {
        let tracker = fixture.tracker.clone();
        calls.spawn(async move { tracker.record("test/subject").await });
    }
    let mut escalations = 0;
    while let Some(outcome) = calls.join_next().await {
        if matches!(
            outcome.expect("join record").expect("record"),
            Outcome::Muted(_)
        ) {
            escalations += 1;
        }
    }
    let vio: i64 = fixture
        .query(
            "SELECT max(value) FILTER (WHERE kind = 'vio') FROM chatbot_abuse_state",
            vec![],
        )
        .await;
    let stage: i64 = fixture
        .query(
            "SELECT max(value) FILTER (WHERE kind = 'mc') FROM chatbot_abuse_state",
            vec![],
        )
        .await;
    assert_eq!((escalations, stage, vio), (4, 4, 1));
    fixture.close().await;
}

#[tokio::test]
async fn prune_removes_only_expired_rows_in_batches() {
    let fixture = Fixture::open(policy(MINUTE, 1, MINUTE, HOUR)).await;
    fixture.record(KEY).await;
    fixture
        .exec(
            "INSERT INTO chatbot_abuse_state (subject, kind, value, expires_at) VALUES ('a', 'vio', 1, 1), ('b', 'vio', 1, 2), ('c', 'vio', 1, NULL)",
            vec![],
        )
        .await;
    let mut pruned = Vec::new();
    for limit in [1, 0, 5, 5] {
        let count = fixture
            .state
            .db
            .write(WriteOptions::default(), move |tx| prune_expired(tx, limit))
            .await
            .expect("prune abuse state");
        pruned.push(count);
    }
    assert_eq!(pruned, [1, 0, 1, 0]);
    let left: i64 = fixture
        .query("SELECT count(*) FROM chatbot_abuse_state", vec![])
        .await;
    assert_eq!(left, 3);
    fixture.close().await;
}

#[test]
fn mute_duration_backs_off_exponentially_up_to_the_cap() {
    let (base, max) = (5 * MINUTE, HOUR);
    for (stage, want) in [
        (0, base),
        (1, base),
        (2, 10 * MINUTE),
        (3, 20 * MINUTE),
        (4, 40 * MINUTE),
        (5, HOUR),
        (100, HOUR),
    ] {
        assert_eq!(next_mute(base, max, stage), want, "stage {stage}");
    }
    assert_eq!(next_mute(2 * HOUR, HOUR, 1), HOUR);
    assert_eq!(
        next_mute(
            Duration::MAX / 2 + Duration::from_nanos(1),
            Duration::MAX,
            2
        ),
        Duration::MAX
    );
}

#[tokio::test]
async fn a_mute_below_millisecond_precision_rolls_back() {
    let fixture = Fixture::open(policy(MINUTE, 1, Duration::from_micros(10), HOUR)).await;
    let error = fixture
        .tracker
        .record(KEY)
        .await
        .expect_err("sub-millisecond mute");
    assert_matches!(error, Error::MuteBelowPrecision, "{error:?}");
    let rows: i64 = fixture
        .query("SELECT count(*) FROM chatbot_abuse_state", vec![])
        .await;
    assert_eq!(rows, 0);
    fixture.close().await;
}
