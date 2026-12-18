use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_emoticon::parse::ordering_partition_key;
use chatbot_state::storage::webhook_inbox::{
    Admitted, ExpiredClaims, InboxPolicy, RecoveryResult, Repository,
};
use iris_client::webhook::{WebhookRequest, decode_message};
use sqlitedb::rusqlite::types::Value;
use tokio_util::bytes::Bytes;

use super::{Draw, Fixture, now_ms, text};
use crate::InboxDrawReconciler;

const POLICY: InboxPolicy = InboxPolicy {
    lease: Duration::from_secs(30),
    terminal_retention: Duration::from_hours(192),
};

fn lapsed_claims() -> ExpiredClaims {
    ExpiredClaims {
        now: SystemTime::now(),
        max_attempts: 6,
        limit: 10,
    }
}

struct Inbox {
    fixture: Fixture,
    repo: Repository,
}

impl Inbox {
    async fn open() -> Self {
        let fixture = Fixture::open(5).await;
        let repo = Repository::new(
            Arc::clone(&fixture.state.db),
            POLICY,
            Arc::new(InboxDrawReconciler),
            ordering_partition_key,
        )
        .expect("valid inbox policy");
        Self { fixture, repo }
    }

    async fn claimed(&self, id: &str) -> String {
        let request = WebhookRequest {
            message_id: id.to_owned(),
            text: "draw".to_owned(),
            room: "room".to_owned(),
            sender: "sender".to_owned(),
            user_id: "user-1".to_owned(),
            thread_id: id.to_owned(),
            ..WebhookRequest::default()
        };
        let body = Bytes::from(serde_json::to_vec(&request).expect("encode webhook"));
        let message = decode_message(&body).expect("decode webhook");
        let admitted = self.repo.admit(&message, &body, None).await.expect("admit");
        assert_eq!(admitted, Admitted::Accepted);
        let claimed = self.repo.claim(1).await.expect("claim");
        assert_eq!(claimed.items.len(), 1);
        claimed.items[0].message_id.clone()
    }

    async fn expire_inbox(&self) {
        self.fixture
            .exec(
                "UPDATE iris_webhook_inbox SET lease_until = ?1 WHERE lease_until IS NOT NULL",
                vec![Value::Integer(now_ms() - 1_000)],
            )
            .await;
    }

    async fn recover(&self) -> RecoveryResult {
        self.repo
            .recover_expired_claims(lapsed_claims(), None)
            .await
            .expect("recover expired claims")
    }

    async fn status(&self, message_id: &str) -> (String, String) {
        let inbox: String = self
            .fixture
            .scalar(
                "SELECT status FROM iris_webhook_inbox WHERE message_id = ?1",
                vec![text(message_id)],
            )
            .await;
        (inbox, self.fixture.draw_state(message_id).await)
    }
}

fn expired<'a>(message_id: &'a str, state: &'a str, charged: bool) -> Draw<'a> {
    Draw {
        message_id,
        state,
        charged,
        expires_in_ms: -1_000,
    }
}

#[tokio::test]
async fn expired_draw_evidence_decides_inbox_recovery() {
    let inbox = Inbox::open().await;
    let started = inbox.claimed("started").await;
    let reserved = inbox.claimed("reserved").await;
    let handed = inbox.claimed("handed").await;
    let plain = inbox.claimed("plain").await;
    inbox
        .fixture
        .insert_draw(&expired(&started, "provider_started", true))
        .await;
    inbox
        .fixture
        .insert_draw(&expired(&reserved, "reserved", true))
        .await;
    inbox
        .fixture
        .insert_draw(&expired(&handed, "handoff_completed", true))
        .await;
    inbox.fixture.set_usage(2).await;
    inbox.expire_inbox().await;
    let recovered = RecoveryResult {
        retried: 2,
        dead: 1,
        unknown: 1,
        permanent: 0,
        completed: 1,
        blocked: 0,
        stale: 0,
    };
    assert_eq!(inbox.recover().await, recovered);
    let manual = ("manual_review".to_owned(), "outcome_unknown".to_owned());
    assert_eq!(inbox.status(&started).await, manual);
    let retried = ("pending".to_owned(), "released".to_owned());
    assert_eq!(inbox.status(&reserved).await, retried);
    let completed = ("completed".to_owned(), "handoff_completed".to_owned());
    assert_eq!(inbox.status(&handed).await, completed);
    let plain_status: String = inbox
        .fixture
        .scalar(
            "SELECT status FROM iris_webhook_inbox WHERE message_id = ?1",
            vec![text(&plain)],
        )
        .await;
    assert_eq!(plain_status, "pending");
    assert_eq!(inbox.fixture.usage().await, 1);
    inbox.fixture.close().await;
}

#[tokio::test]
async fn live_draw_or_live_inbox_claim_is_left_alone() {
    let inbox = Inbox::open().await;
    let live_draw = inbox.claimed("live-draw").await;
    inbox
        .fixture
        .insert_draw(&Draw {
            expires_in_ms: 3_600_000,
            ..expired(&live_draw, "provider_started", false)
        })
        .await;
    inbox.expire_inbox().await;
    let live_inbox = inbox.claimed("live-inbox").await;
    inbox
        .fixture
        .insert_draw(&expired(&live_inbox, "provider_started", false))
        .await;
    assert_eq!(
        inbox.recover().await,
        RecoveryResult {
            blocked: 1,
            ..RecoveryResult::default()
        }
    );
    let untouched = ("processing".to_owned(), "provider_started".to_owned());
    assert_eq!(inbox.status(&live_draw).await, untouched);
    assert_eq!(inbox.status(&live_inbox).await, untouched);
    inbox.fixture.close().await;
}

#[tokio::test]
async fn failed_recovery_rolls_back_draw_expiry_and_refund() {
    let inbox = Inbox::open().await;
    let reserved = inbox.claimed("reserved").await;
    let unknown = inbox.claimed("unknown").await;
    inbox
        .fixture
        .insert_draw(&expired(&reserved, "reserved", true))
        .await;
    inbox
        .fixture
        .insert_draw(&expired(&unknown, "provider_started", false))
        .await;
    inbox.fixture.set_usage(1).await;
    inbox.expire_inbox().await;
    inbox
        .fixture
        .exec(
            "DELETE FROM chatbot_webhook_inbox_metadata WHERE inbox_id = (SELECT id FROM iris_webhook_inbox WHERE message_id = ?1)",
            vec![text(&unknown)],
        )
        .await;
    let failed = inbox
        .repo
        .recover_expired_claims(lapsed_claims(), None)
        .await
        .expect_err("metadata missing");
    assert!(failed.to_string().contains("metadata missing"), "{failed}");
    let untouched = ("processing".to_owned(), "reserved".to_owned());
    assert_eq!(inbox.status(&reserved).await, untouched);
    assert_eq!(inbox.fixture.draw_state(&unknown).await, "provider_started");
    assert_eq!(inbox.fixture.usage().await, 1);
    inbox.fixture.close().await;
}
