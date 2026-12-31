use std::assert_matches;
use std::time::{Duration, SystemTime};

use super::{Fixture, ROOM, at, message, policy};
use crate::{Error, PruneResult, PruneSettings, Resolution, claim_id};

#[test]
fn settings_reject_zero_bounds() {
    let day = Duration::from_hours(24);
    for (retention, interval, batch) in [
        (Duration::ZERO, day, 1),
        (day, Duration::ZERO, 1),
        (day, day, 0),
    ] {
        assert_matches!(
            PruneSettings::new(retention, interval, batch),
            Err(Error::Invalid(_))
        );
    }
    let settings = PruneSettings::new(day, Duration::from_mins(5), 10).expect("valid");
    assert_eq!(settings.interval(), Duration::from_mins(5));
}

async fn delivered_expired_and_pending() -> Fixture {
    let fixture = Fixture::open(&policy()).await;
    for index in 0..5 {
        let source = format!("{}", 1_000 + index);
        let mention = message("10", &source, &["20", "30"]);
        fixture.admit(&mention, at(index)).await;
    }
    fixture.admit(&message("20", "2000", &[]), at(3_600)).await;
    let id = claim_id(ROOM, "20", "2000");
    fixture.prepare(&id).await;
    let completed = fixture.repository.complete_claim(&id, at(3_700)).await;
    completed.expect("complete");
    fixture
        .admit(&message("10", "1100", &["40"]), at(10_000))
        .await;
    fixture.metrics.take();
    fixture
}

#[tokio::test]
async fn prune_drains_in_batches_and_reports_pending() {
    let fixture = delivered_expired_and_pending().await;
    let before = at(5_000);
    let first = fixture.repository.prune(before, 2).await.expect("prune");
    let drained = PruneResult {
        expired_pending: 5,
        deleted_items: 5,
        deleted_claims: 1,
        pending: 1,
    };
    assert_eq!(first, drained);
    let second = fixture.repository.prune(before, 2).await.expect("prune");
    let settled = PruneResult {
        pending: 1,
        ..PruneResult::default()
    };
    assert_eq!(second, settled);
    let recorded = fixture.metrics.take();
    assert_eq!(recorded.resolves, [(Resolution::Expired, 5)]);
    assert_eq!(recorded.pending, [1, 1]);
    assert_eq!(fixture.items().await.len(), 6);
    let invalid = fixture.repository.prune(before, 0).await;
    assert_matches!(invalid, Err(Error::Invalid(_)));
    fixture.close().await;
}

#[tokio::test]
async fn prune_once_uses_the_retention_window() {
    let fixture = Fixture::open(&policy()).await;
    let recent = SystemTime::now();
    fixture.admit(&message("10", "1000", &["20"]), recent).await;
    let settings =
        PruneSettings::new(Duration::from_hours(1), Duration::from_mins(1), 100).expect("settings");
    let result = fixture
        .repository
        .prune_once(&settings)
        .await
        .expect("prune");
    assert_eq!(
        result,
        PruneResult {
            pending: 1,
            ..PruneResult::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn expiry_crosses_a_full_page_of_locked_claims_with_equal_timestamps() {
    let fixture = Fixture::open(&policy()).await;
    fixture
        .admit(&message("10", "1000", &["20", "30"]), at(0))
        .await;
    let mut claims = [claim_id(ROOM, "20", "2000"), claim_id(ROOM, "30", "3000")];
    for (user, id) in [("20", "2000"), ("30", "3000")] {
        fixture.admit(&message(user, id, &[]), at(3600)).await;
    }
    claims.sort();
    fixture
        .state
        .exec("UPDATE mention_digest_claims SET created_at=1000", vec![])
        .await
        .expect("tie");
    let [first, second] = claims;
    let repository = &fixture.repository;
    let held = repository.locks.lock(&first).await;
    fixture.metrics.take();
    repository.prune(at(1), 1).await.expect("expiry");
    assert_eq!(
        fixture.claim_state(&first).await.expect("busy").0,
        "preparing"
    );
    assert_eq!(
        fixture.claim_state(&second).await.expect("expired").0,
        "failed"
    );
    assert_eq!(
        fixture.metrics.take().resolves,
        [(Resolution::PermanentFailure, 1)]
    );
    drop(held);
    repository.prune(at(1), 1).await.expect("next sweep");
    assert_eq!(
        fixture.claim_state(&first).await.expect("unlocked").0,
        "failed"
    );
    assert_eq!(
        fixture.metrics.take().resolves,
        [(Resolution::PermanentFailure, 1)]
    );
    fixture.close().await;
}
