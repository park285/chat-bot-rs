use std::sync::Arc;
use std::time::Duration;

use super::{Fixture, ItemRow, Metrics, ROOM, Recorded, at, message, policy, row};
use crate::bot::mentioninbox::{
    AdmissionMetrics, AdmissionRecorder, ClaimResult, ClaimState, Error, PolicyPhase, PolicyScope,
    RecordResult, Resolution, claim_id,
};
use crate::platform::errorchain::Chain;

const DAY: u64 = 24 * 60 * 60;

fn pending(target: &str) -> ItemRow {
    row(target, "pending", "")
}

#[tokio::test]
async fn mentions_are_captured_once_per_target() {
    let fixture = Fixture::open(&policy()).await;
    let mention = message("10", "1000", &["20", "30", "10", "20", "0", "abc"]);
    fixture.admit(&mention, at(0)).await;
    fixture.admit(&mention, at(1)).await;
    assert_eq!(fixture.items().await, [pending("20"), pending("30")]);
    assert_eq!(
        fixture.metrics.take(),
        Recorded {
            records: vec![(RecordResult::Stored, 2), (RecordResult::Duplicate, 2)],
            claims: vec![ClaimResult::Empty, ClaimResult::Empty],
            ..Recorded::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn returning_user_claims_due_mentions_once() {
    let fixture = Fixture::open(&policy()).await;
    fixture.admit(&message("10", "1000", &["20"]), at(0)).await;
    fixture.admit(&message("20", "2000", &[]), at(3_600)).await;
    fixture.admit(&message("20", "2001", &[]), at(3_700)).await;
    let id = claim_id(ROOM, "20", "2000");
    let claim = fixture.active_claim(" 20 ").await;
    let shape = (
        claim.state,
        claim.reply_thread_id.as_str(),
        claim.reply_thread_scope,
    );
    assert_eq!(claim.id, id);
    assert_eq!(shape, (ClaimState::Preparing, "2000", 2));
    assert_eq!((claim.remaining_count, claim.returned_at), (0, at(3_600)));
    let items = fixture.claim_items(&id).await;
    let item = &items[0];
    assert_eq!(items.len(), 1);
    assert_eq!(
        (
            item.sender_user_id.as_str(),
            item.sender_name_snapshot.as_str()
        ),
        ("10", "name-10")
    );
    assert_eq!(
        (
            item.source_message_id.as_str(),
            item.source_thread_scope,
            item.resolution
        ),
        ("1000", 1, None)
    );
    let claims = fixture.metrics.take().claims;
    let expected = [
        ClaimResult::Empty,
        ClaimResult::Created,
        ClaimResult::ActiveExists,
    ];
    assert_eq!(claims, expected);
    fixture.close().await;
}

#[tokio::test]
async fn recent_and_expired_mentions_resolve_without_a_claim() {
    let fixture = Fixture::open(&policy()).await;
    fixture.admit(&message("10", "1000", &["20"]), at(0)).await;
    fixture.admit(&message("20", "2000", &[]), at(60)).await;
    fixture
        .admit(&message("10", "1001", &["20"]), at(100))
        .await;
    fixture
        .admit(&message("20", "2001", &[]), at(100 + 8 * DAY))
        .await;
    let resolutions: Vec<_> = fixture
        .items()
        .await
        .into_iter()
        .map(|item| item.2)
        .collect();
    assert_eq!(
        resolutions,
        [Some("recent_return".to_owned()), Some("expired".to_owned())]
    );
    let recorded = fixture.metrics.take();
    assert_eq!(
        recorded.resolves,
        [(Resolution::RecentReturn, 1), (Resolution::Expired, 1)]
    );
    assert!(!recorded.claims.contains(&ClaimResult::Created));
    fixture.close().await;
}

#[tokio::test]
async fn claim_limit_leaves_a_remaining_count() {
    let mut limited = policy();
    limited.claim_limit = 2;
    let fixture = Fixture::open(&limited).await;
    for (offset, source) in [(0, "1000"), (1, "1001"), (2, "1002")] {
        fixture
            .admit(&message("10", source, &["20"]), at(offset))
            .await;
    }
    fixture.admit(&message("20", "2000", &[]), at(3_600)).await;
    let id = claim_id(ROOM, "20", "2000");
    assert_eq!(
        fixture.claim_state(&id).await,
        Some(("preparing".to_owned(), 0, 1))
    );
    let sources: Vec<_> = fixture
        .repository
        .list_claim_items(&id)
        .await
        .expect("items")
        .into_iter()
        .map(|item| item.source_message_id)
        .collect();
    assert_eq!(sources, ["1000", "1001"]);
    fixture.close().await;
}

async fn admit_under(
    policy: &crate::bot::mentioninbox::Policy,
    user: &str,
    mentions: &[&str],
) -> (Recorded, usize) {
    let fixture = Fixture::open(policy).await;
    fixture.admit(&message(user, "1000", mentions), at(0)).await;
    let result = (fixture.metrics.take(), fixture.items().await.len());
    fixture.close().await;
    result
}

#[tokio::test]
async fn room_policies_skip_the_whole_message() {
    let mut disabled = policy();
    disabled.disabled_room_ids = vec![format!(" {ROOM} ")];
    let mut banned = policy();
    banned.banned_room_ids = vec![ROOM.to_owned()];
    let skipped = Recorded {
        records: vec![(RecordResult::Skipped, 1)],
        ..Recorded::default()
    };
    let (recorded, items) = admit_under(&disabled, "10", &["20"]).await;
    assert_eq!(items, 0);
    assert_eq!(
        recorded,
        Recorded {
            blocks: vec![(PolicyPhase::Admission, PolicyScope::Room, 1)],
            ..skipped.clone()
        }
    );
    assert_eq!(admit_under(&banned, "10", &["20"]).await, (skipped, 0));
}

#[tokio::test]
async fn user_policies_filter_targets_and_returns() {
    let mut disabled = policy();
    disabled.disabled_user_ids = vec!["20".to_owned()];
    let (recorded, items) = admit_under(&disabled, "10", &["20", "30"]).await;
    assert_eq!(items, 1);
    assert_eq!(
        recorded.blocks,
        [(PolicyPhase::Admission, PolicyScope::User, 1)]
    );
    let (returning, _) = admit_under(&disabled, "20", &[]).await;
    assert_eq!(
        returning,
        Recorded {
            records: vec![(RecordResult::Skipped, 1)],
            blocks: vec![(PolicyPhase::Admission, PolicyScope::User, 1)],
            ..Recorded::default()
        }
    );
    let mut banned = policy();
    banned.banned_user_ids = vec!["10".to_owned(), "30".to_owned()];
    assert_eq!(admit_under(&banned, "10", &["20"]).await.1, 0);
    let (recorded, items) = admit_under(&banned, "20", &["30", "40"]).await;
    assert_eq!(items, 1);
    assert_eq!(recorded.records, [(RecordResult::Stored, 1)]);
}

#[tokio::test]
async fn unusable_messages_are_skipped() {
    let fixture = Fixture::open(&policy()).await;
    let mut mine = message("10", "1000", &["20"]);
    mine.json.is_mine = Some(true);
    let mut routed = message("10", "1001", &["20"]);
    routed.json.route = "elsewhere".to_owned();
    let unidentified = message("10", "-5", &["20"]);
    let anonymous = message(" ", "1003", &["20"]);
    let mut roomless = message("10", "1004", &["20"]);
    roomless.room = "room".to_owned();
    for skipped in [mine, routed, unidentified, anonymous, roomless] {
        fixture.admit(&skipped, at(0)).await;
    }
    assert_eq!(fixture.items().await.len(), 0);
    assert_eq!(
        fixture.metrics.take().records,
        [(RecordResult::Skipped, 1); 5]
    );
    fixture.close().await;
}

#[tokio::test]
async fn profile_events_never_trigger_a_return() {
    let fixture = Fixture::open(&policy()).await;
    fixture.admit(&message("10", "1000", &["20"]), at(0)).await;
    let mut renamed = message("20", "2000", &[]);
    renamed.json.message_type = " member_nickname_updated ".to_owned();
    fixture.admit(&renamed, at(3_600)).await;
    assert_eq!(fixture.items().await, [pending("20")]);
    let recorded = fixture.metrics.take();
    assert_eq!(
        recorded.records,
        [(RecordResult::Stored, 1), (RecordResult::Skipped, 1)]
    );
    fixture.close().await;
}

#[tokio::test]
async fn thread_context_is_captured_and_replied_to() {
    let fixture = Fixture::open(&policy()).await;
    let mut threaded = message("10", "1000", &["20"]);
    threaded.json.thread_scope = Some(3);
    threaded.json.thread_id = Some(" 555 ".to_owned());
    fixture.admit(&threaded, at(0)).await;
    let mut reply = message("20", "2000", &[]);
    reply.json.thread_scope = Some(2);
    reply.json.thread_id = Some("777".to_owned());
    fixture.admit(&reply, at(3_600)).await;
    let claim = fixture.active_claim("20").await;
    assert_eq!(claim.reply_thread_id, "777");
    let items = fixture.claim_items(&claim.id).await;
    assert_eq!(
        (
            items[0].source_thread_scope,
            items[0].source_thread_id.as_str()
        ),
        (3, "555")
    );
    let mut broken = message("30", "3000", &[]);
    broken.json.thread_scope = Some(2);
    broken.json.thread_id = Some("abc".to_owned());
    fixture.admit(&broken, at(3_700)).await;
    assert_eq!(
        fixture.metrics.take().records,
        [(RecordResult::Stored, 1), (RecordResult::Skipped, 1)]
    );
    fixture.close().await;
}

#[test]
fn recorder_requires_retention_and_respects_disablement() {
    let metrics = Arc::new(Metrics::default()) as Arc<dyn AdmissionMetrics>;
    let mut unbounded = policy();
    unbounded.retention = Duration::ZERO;
    assert!(matches!(
        AdmissionRecorder::new(&unbounded, Arc::clone(&metrics)),
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn disabled_inbox_records_nothing() {
    let mut disabled = policy();
    disabled.enabled = false;
    assert_eq!(
        admit_under(&disabled, "10", &["20"]).await,
        (Recorded::default(), 0)
    );
}

async fn exec(fixture: &Fixture, statement: &str) {
    fixture
        .state
        .exec(statement, Vec::new())
        .await
        .expect(statement);
}

#[tokio::test]
async fn a_failing_statement_rolls_back_the_whole_admission() {
    let fixture = Fixture::open(&policy()).await;
    fixture.admit(&message("10", "1000", &["20"]), at(0)).await;
    fixture.metrics.take();
    let trigger = "CREATE TRIGGER fail_digest_claim BEFORE INSERT ON mention_digest_claims \
                   BEGIN SELECT RAISE(ABORT, 'injected digest claim failure'); END";
    exec(&fixture, trigger).await;
    let returning = message("20", "2000", &["30"]);
    let (recorder, rejected) = (Arc::clone(&fixture.recorder), returning.clone());
    let failed = fixture
        .state
        .db
        .write(sqlitedb::WriteOptions::default(), move |tx| {
            super::record_message(&recorder, tx, &rejected, at(3_600))
        })
        .await
        .map_err(Error::from_write);
    let error = Chain(&failed.err().expect("injected failure")).to_string();
    assert!(error.contains("injected digest claim failure"), "{error}");
    assert_eq!(fixture.items().await, [pending("20")]);
    assert_eq!(fixture.metrics.take(), Recorded::default());
    exec(&fixture, "DROP TRIGGER fail_digest_claim").await;
    fixture.admit(&returning, at(3_600)).await;
    let id = claim_id(ROOM, "20", "2000");
    assert_eq!(
        fixture.claim_state(&id).await,
        Some(("preparing".to_owned(), 0, 0))
    );
    let targets: Vec<_> = fixture
        .items()
        .await
        .into_iter()
        .map(|item| (item.0, item.3))
        .collect();
    assert_eq!(
        targets,
        [("20".to_owned(), Some(id)), ("30".to_owned(), None)]
    );
    let observed = fixture.metrics.take();
    assert_eq!(
        (observed.records, observed.claims),
        (vec![(RecordResult::Stored, 1)], vec![ClaimResult::Created])
    );
    fixture.close().await;
}
