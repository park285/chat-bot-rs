use super::super::Disposition;
use super::{Fixture, RETURN_LOG, returning};
use crate::bot::mentioninbox::SendResult;

#[tokio::test]
async fn mention_delivery_prepares_sends_and_confirms_digest_once() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    fixture.assert_delivered_once(&claim).await;
    let visible = fixture.iris.visible();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].thread_id.as_deref(), Some(RETURN_LOG));
    assert_eq!(fixture.metrics.sends(), [SendResult::Success]);
    fixture.close().await;
}
