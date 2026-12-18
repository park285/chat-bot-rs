use super::{Fixture, Logs, Names, permanent, returning};

const CANARY_NICKNAME: &str = "카나리닉네임";
const CANARY_USER_ID: &str = "8691114094424718810";

fn canary_names(unavailable: bool) -> Names {
    Names {
        unavailable,
        ..Names::with(&[(CANARY_USER_ID, CANARY_NICKNAME)])
    }
}

#[tokio::test]
async fn delivered_digest_logs_no_names_ids_or_body() {
    let (logs, _capture) = Logs::capture();
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&[CANARY_USER_ID]).await;
    fixture
        .controller(Some(canary_names(false)))
        .handle_return(&returning(), None)
        .await;
    fixture.assert_delivered_once(&claim).await;
    let body = fixture.iris.visible()[0].body.clone();
    assert!(body.contains(CANARY_NICKNAME), "{body}");
    assert_eq!(logs.messages(), ["mention_digest_delivered"]);
    let logged_claim = logs.field("mention_digest_delivered", "claim");
    assert!(!logged_claim.is_empty() && claim.starts_with(&logged_claim));
    logs.assert_absent(&[CANARY_NICKNAME, CANARY_USER_ID, &body]);
    fixture.close().await;
}

#[tokio::test]
async fn failed_delivery_logs_no_names_ids_or_body() {
    let (logs, _capture) = Logs::capture();
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&[CANARY_USER_ID]).await;
    fixture.iris.fail_next([permanent()]);
    fixture
        .controller(Some(canary_names(true)))
        .handle_return(&returning(), None)
        .await;
    let row = fixture.claim_row(&claim).await.expect("claim row");
    assert_eq!(row.state, "failed");
    let body = row.body.unwrap_or_default();
    assert!(body.contains(CANARY_USER_ID), "{body}");
    assert_eq!(
        logs.messages(),
        [
            "mention_digest_profile_lookup_failed",
            "mention_digest_send_failed",
        ]
    );
    logs.assert_absent(&[CANARY_NICKNAME, CANARY_USER_ID, &body]);
    fixture.close().await;
}
