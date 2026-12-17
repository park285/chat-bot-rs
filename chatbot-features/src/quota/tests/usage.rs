use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::StateDb;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use time::{Date, Month, PrimitiveDateTime, Time};
use tokio::task::JoinSet;

use super::{Fixture, USER, text, today};
use crate::quota::ledger::{Reserved, reserve_usage};
use crate::quota::{Enforcer, Error, Snapshot};

async fn reserve(db: &StateDb, user_id: &str, limit: i64) -> Result<Reserved, Error> {
    let (user_id, date) = (user_id.to_owned(), today());
    db.write(WriteOptions::default(), move |tx| {
        reserve_usage(tx, &user_id, &date, limit)
    })
    .await
    .map_err(Error::from_write)
}

const fn allowed(used: i64) -> Reserved {
    Reserved {
        allowed: true,
        used,
    }
}

const fn denied(used: i64) -> Reserved {
    Reserved {
        allowed: false,
        used,
    }
}

#[tokio::test]
async fn reservations_count_up_to_the_limit() {
    let fixture = Fixture::open(5).await;
    let db = &fixture.state.db;
    assert_eq!(fixture.usage().await, 0);
    assert_eq!(reserve(db, USER, 5).await.expect("first"), allowed(1));
    assert_eq!(reserve(db, USER, 5).await.expect("second"), allowed(2));
    assert_eq!(fixture.usage().await, 2);
    assert_eq!(reserve(db, USER, 2).await.expect("third"), denied(2));
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_reservations_never_exceed_the_limit() {
    let fixture = Fixture::open(5).await;
    let mut reservations = JoinSet::new();
    for _ in 0..8 {
        let db = Arc::clone(&fixture.state.db);
        reservations.spawn(async move { reserve(&db, USER, 5).await });
    }
    let allowed = reservations
        .join_all()
        .await
        .into_iter()
        .map(|reserved| reserved.expect("reserve usage"))
        .filter(|reserved| reserved.allowed)
        .count();
    assert_eq!(allowed, 5);
    assert_eq!(fixture.usage().await, 5);
    fixture.close().await;
}

#[tokio::test]
async fn nonpositive_limits_deny_without_creating_rows() {
    let fixture = Fixture::open(5).await;
    for limit in [0, -1] {
        let reserved = reserve(&fixture.state.db, USER, limit)
            .await
            .expect("reserve");
        assert_eq!(reserved, denied(0));
    }
    let rows: i64 = fixture
        .scalar("SELECT count(*) FROM image_quota_usage", Vec::new())
        .await;
    assert_eq!(rows, 0);
    fixture.close().await;
}

#[tokio::test]
async fn denial_does_not_rewrite_the_usage_row() {
    let fixture = Fixture::open(1).await;
    reserve(&fixture.state.db, USER, 1).await.expect("first");
    fixture
        .exec(
            "CREATE TRIGGER reject_quota_rewrite BEFORE UPDATE ON image_quota_usage BEGIN SELECT RAISE(ABORT, 'quota row rewritten on deny'); END",
            Vec::new(),
        )
        .await;
    let reserved = reserve(&fixture.state.db, USER, 1).await.expect("denied");
    assert_eq!(reserved, denied(1));
    fixture.close().await;
}

fn utc_afternoon() -> SystemTime {
    let date = Date::from_calendar_date(2026, Month::July, 18).expect("valid date");
    let time = Time::from_hms(15, 0, 0).expect("valid time");
    PrimitiveDateTime::new(date, time).assume_utc().into()
}

#[tokio::test]
async fn snapshot_reads_the_kst_day_without_reserving() {
    let fixture = Fixture::open(3).await;
    fixture
        .exec(
            "INSERT INTO image_quota_usage (user_id, used_date, usage_count) VALUES (?1, '2026-07-19', 2)",
            vec![text("user-1")],
        )
        .await;
    let enforcer = Enforcer {
        db: Arc::clone(&fixture.state.db),
        limit: 3,
        clock: utc_afternoon,
    };
    let snapshot = enforcer.snapshot("user-1").await.expect("snapshot");
    let kst_day = Date::from_calendar_date(2026, Month::July, 19).expect("valid date");
    assert_eq!(
        snapshot,
        Snapshot {
            used: 2,
            limit: 3,
            used_date: kst_day,
        }
    );
    let count: i64 = fixture
        .scalar(
            "SELECT usage_count FROM image_quota_usage WHERE user_id = ?1",
            vec![Value::Text("user-1".to_owned())],
        )
        .await;
    assert_eq!(count, 2);
    fixture.close().await;
}

#[tokio::test]
async fn enforcer_reports_its_limit_and_exceeded_message() {
    let fixture = Fixture::open(7).await;
    assert_eq!(fixture.enforcer.limit(), 7);
    let exceeded = Error::Exceeded { used: 4, limit: 7 };
    assert_eq!(exceeded.to_string(), "image quota exceeded: used 4 of 7");
    assert!(exceeded.is_exceeded());
    fixture.close().await;
}
