use std::assert_matches;
use std::task::Poll;
use std::time::Duration;

use tokio_util::bytes::Bytes;

use super::{Fixture, Row, body, message, request};
use crate::storage::webhook_inbox::{ClaimResult, Error, Settlement};

const DECODE_FAILURE: &str = "webhook inbox payload decode failed";
const RELEASED_AFTER_CLAIM: &str = "SELECT count(*) FROM iris_webhook_inbox WHERE status = 'pending' AND attempts = 0 AND claim_token IS NULL AND updated_at > created_at";

#[tokio::test]
async fn claim_leases_only_the_partition_head() {
    let fixture = Fixture::open().await;
    fixture.admit_in("first", "").await;
    fixture.admit_in("second", "").await;
    let claimed = fixture.claim(10).await;
    let heads: Vec<_> = claimed
        .items
        .iter()
        .map(|item| {
            (
                item.message_id.as_str(),
                item.attempts,
                item.message.msg.as_str(),
            )
        })
        .collect();
    assert_eq!(heads, [("message:first", 1, "hello")]);
    let item = &claimed.items[0];
    assert_eq!(item.claim_token.len(), 32);
    assert!(
        item.claim_token
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
    assert_eq!(fixture.claim(10).await, ClaimResult::default());
    fixture.settle(item, Settlement::Succeeded).await;
    assert_eq!(fixture.claim_one().await.message_id, "message:second");
    fixture.close().await;
}

#[tokio::test]
async fn claim_runs_different_threads_in_parallel() {
    let fixture = Fixture::open().await;
    fixture.admit_in("a", "thread-a").await;
    fixture.admit_in("b", "thread-b").await;
    assert_eq!(fixture.claim(10).await.items.len(), 2);
    fixture.close().await;
}

#[tokio::test]
async fn undecodable_payload_is_dead_lettered_inside_the_claim() {
    let fixture = Fixture::open().await;
    let broken = message(&body(&request("broken", "")));
    fixture
        .repo
        .admit(&broken, &Bytes::from_static(b"{}"), None)
        .await
        .expect("admit undecodable payload");
    fixture.admit_in("next", "").await;
    let claimed = fixture.claim(10).await;
    let id = fixture
        .count("SELECT id FROM iris_webhook_inbox WHERE message_id = 'message:broken'")
        .await;
    assert_eq!(
        (claimed.items.len(), claimed.decode_failed_row_ids),
        (0, vec![id])
    );
    assert_eq!(
        fixture.row("broken").await,
        Row::terminal("manual_review", Some(DECODE_FAILURE), 1, DECODE_FAILURE)
    );
    assert_eq!(fixture.claim_one().await.message_id, "message:next");
    fixture.close().await;
}

#[tokio::test]
async fn unknown_claim_commit_leaves_the_row_claimable_once() {
    let fixture = Fixture::open().await;
    fixture.admit_in("unknown", "").await;
    let admitted = fixture.row("unknown").await;
    fixture.fail_commits_after("UPDATE").await;
    let failed = fixture
        .repo
        .claim(10)
        .await
        .expect_err("claim commit must fail");
    assert_matches!(
        failed,
        Error::ClaimUnknown { release: None, .. },
        "{failed:?}"
    );
    assert_eq!(fixture.row("unknown").await, admitted);
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM iris_webhook_inbox WHERE claim_token IS NOT NULL")
            .await,
        0
    );
    fixture.allow_commits().await;
    let item = fixture.claim_one().await;
    assert_eq!(
        (item.message_id.as_str(), item.attempts),
        ("message:unknown", 1)
    );
    fixture.close().await;
}

#[tokio::test]
async fn claim_without_metadata_rolls_back() {
    let fixture = Fixture::open().await;
    fixture.admit_in("orphan", "").await;
    fixture
        .exec("DELETE FROM chatbot_webhook_inbox_metadata", Vec::new())
        .await;
    let failed = fixture
        .repo
        .claim(10)
        .await
        .expect_err("metadata is missing");
    assert_eq!(
        failed.to_string(),
        "webhook inbox metadata missing for claim"
    );
    assert_eq!(
        fixture
            .count(
                "SELECT count(*) FROM iris_webhook_inbox WHERE status = 'pending' AND attempts = 0"
            )
            .await,
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn dropped_claim_releases_its_rows() {
    let fixture = Fixture::open().await;
    fixture.admit_in("dropped", "").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut claim = Box::pin(fixture.repo.claim(10));
    let first = std::future::poll_fn(|context| Poll::Ready(claim.as_mut().poll(context))).await;
    assert!(first.is_pending(), "claim finished before it was dropped");
    drop(claim);
    let mut released = false;
    for _ in 0..3000 {
        released = fixture.count(RELEASED_AFTER_CLAIM).await == 1;
        if released {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(released, "dropped claim left its row leased");
    assert_eq!(fixture.claim_one().await.attempts, 1);
    fixture.close().await;
}

#[tokio::test]
async fn claim_inbox_sql_rejects_non_pending_rows() {
    use sqlitedb::WriteOptions;
    use sqlitedb::rusqlite::{OptionalExtension, params};

    let fixture = Fixture::open().await;
    fixture.admit_in("busy", "").await;
    let item = fixture.claim_one().await;
    let id = item.id;
    let claimed = fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| {
            tx.query_row(
                super::super::queries::CLAIM_INBOX,
                params![
                    super::super::SCOPE,
                    id,
                    "second-token",
                    9_999_999_999_999_i64,
                    1_i64
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(Error::sql("claim busy row directly"))
        })
        .await
        .expect("execute claim_inbox guard query");
    assert_eq!(claimed, None);
    let stored = fixture
        .state
        .db
        .read(move |connection| {
            connection
                .query_row(
                    "SELECT attempts, claim_token FROM iris_webhook_inbox WHERE id = ?1",
                    params![id],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(Error::sql("inspect processing row"))
        })
        .await
        .expect("inspect processing row");
    assert_eq!(stored, (1, item.claim_token));
    fixture.close().await;
}

#[tokio::test]
async fn late_and_busy_partition_heads_cannot_hide_other_eligible_partitions() {
    let f = Fixture::open().await;
    f.admit_in("running", "a").await;
    let running = f.claim_one().await;
    for (id, thread) in [
        ("late", "b"),
        ("second-a", "a"),
        ("second-b", "b"),
        ("third-b", "b"),
        ("c", "c"),
        ("d", "d"),
        ("e", "e"),
        ("f", "f"),
    ] {
        f.admit_in(id, thread).await;
    }
    f.exec(
        "UPDATE iris_webhook_inbox SET available_at = CASE message_id
             WHEN 'message:late' THEN 9999999999999 WHEN 'message:c' THEN 3
             WHEN 'message:d' THEN 2 WHEN 'message:e' THEN 2 WHEN 'message:f' THEN 2 ELSE 1 END,
             created_at = iif(message_id='message:d', 8, 7) WHERE status='pending'",
        vec![],
    )
    .await;
    for expected in [["message:e", "message:f"], ["message:d", "message:c"]] {
        let batch = f.claim(2).await;
        let messages: Vec<_> = batch.items.iter().map(|i| i.message_id.as_str()).collect();
        assert_eq!(messages, expected);
        for item in &batch.items {
            f.settle(item, Settlement::Succeeded).await;
        }
    }
    let blocked = f.claim(2).await;
    assert_eq!(blocked.items.len(), 0);
    assert!(blocked.next_available_at.is_some());
    f.settle(&running, Settlement::Succeeded).await;
    assert_eq!(f.claim_one().await.message_id, "message:second-a");
    f.close().await;
}

#[tokio::test]
async fn queued_claim_rechecks_dispatch_inside_the_writer() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let fixture = Fixture::open().await;
    fixture.admit_in("queued", "lane").await;
    let release = fixture.state.hold_writer().await;
    let ready = Arc::new(AtomicBool::new(true));
    let gate = Arc::clone(&ready);
    let mut claim = Box::pin(
        fixture
            .repo
            .claim_when(1, move || gate.load(Ordering::Acquire)),
    );
    let first = std::future::poll_fn(|cx| Poll::Ready(claim.as_mut().poll(cx))).await;
    assert!(first.is_pending());
    ready.store(false, Ordering::Release);
    release.send(()).expect("release writer");
    assert_eq!(claim.await.expect("paused claim"), ClaimResult::default());
    let paused = fixture.repo.poll(1, || false).await.expect("paused poll");
    assert_eq!(paused, ClaimResult::default());
    assert_eq!(fixture.row("queued").await, Row::pending(0, "", false));
    ready.store(true, Ordering::Release);
    let batch = fixture
        .repo
        .poll(1, move || ready.load(Ordering::Acquire))
        .await
        .expect("resume");
    assert_eq!(batch.items[0].attempts, 1);
    fixture.close().await;
}

async fn poll_with_busy_writer(fixture: &Fixture) -> ClaimResult {
    let release = fixture.state.hold_writer().await;
    let poll = tokio::time::timeout(Duration::from_secs(2), fixture.repo.poll(8, || true)).await;
    release.send(()).expect("release writer");
    poll.expect("idle poll waited for the writer")
        .expect("poll")
}

#[tokio::test]
async fn empty_busy_and_deferred_partitions_do_not_open_a_writer() {
    let fixture = Fixture::open().await;
    assert_eq!(
        poll_with_busy_writer(&fixture).await,
        ClaimResult::default()
    );
    fixture.admit_in("head", "thread").await;
    fixture.admit_in("next", "thread").await;
    let head = fixture.claim_one().await;
    assert_eq!(
        poll_with_busy_writer(&fixture).await,
        ClaimResult::default()
    );
    let available_at = crate::storage::statedb::from_unix_ms(super::now_ms() + 60_000);
    fixture
        .settle(&head, Settlement::Unattempted { available_at })
        .await;
    assert_eq!(
        poll_with_busy_writer(&fixture).await,
        ClaimResult {
            next_available_at: Some(available_at),
            ..ClaimResult::default()
        }
    );
    fixture.admit_in("free", "independent").await;
    let ready = fixture.repo.poll(8, || true).await.expect("claim due head");
    assert_eq!(ready.next_available_at, Some(available_at));
    assert_eq!(ready.items.len(), 1);
    assert_eq!(ready.items[0].message_id, "message:free");
    fixture.close().await;
}

#[tokio::test]
async fn a_blocked_prefix_never_hides_ready_partitions_or_overfills_a_batch() {
    let f = Fixture::open().await;
    f.admit_in("busy", "thread").await;
    let busy = f.claim_one().await;
    for index in 0..66 {
        f.admit_in(&format!("waiting-{index}"), "thread").await;
    }
    for index in 0..20 {
        f.admit_in(&format!("free-{index}"), &format!("other-{index}"))
            .await;
    }
    for (start, count) in [(0, 16), (16, 4)] {
        let batch = f.repo.poll(16, || true).await.expect("claim");
        assert_eq!(batch.items.len(), count);
        for (offset, item) in batch.items.iter().enumerate() {
            assert_eq!(item.message_id, format!("message:free-{}", start + offset));
        }
    }
    assert_eq!(poll_with_busy_writer(&f).await, ClaimResult::default());
    f.settle(&busy, Settlement::Succeeded).await;
    let resumed = f.repo.poll(usize::MAX, || true).await.expect("claim");
    assert_eq!(resumed.items[0].message_id, "message:waiting-0");
    f.close().await;
}
