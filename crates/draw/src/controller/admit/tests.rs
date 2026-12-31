use super::reserve_owned;
use crate::controller::tests::{Harness, context};
use chatbot_inbox::{Outcome, Processing};
use chatbot_quota::DrawRequest;
use std::sync::Arc;
use std::time::Duration;

async fn wait_for_charge(harness: &Harness) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while harness.used().await == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "reservation not committed"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn dropping_the_reservation_receiver_refunds_only_its_own_charge() {
    let harness = Harness::new(vec![]).await;
    let request = DrawRequest::new(&context(), false, Duration::from_secs(300));
    let processing = Processing::default();
    let handoff = reserve_owned(&processing, Arc::clone(&harness.quota), request.clone(), ());
    wait_for_charge(&harness).await;
    drop(handoff);
    assert_eq!(processing.settled().await, Outcome::Success);
    assert_eq!(harness.used().await, 0);
    harness
        .quota
        .reserve_draw(request.clone(), None)
        .await
        .expect("newer reservation");
    let duplicate = Processing::default();
    drop(reserve_owned(
        &duplicate,
        Arc::clone(&harness.quota),
        request,
        (),
    ));
    assert_eq!(duplicate.settled().await, Outcome::Success);
    assert_eq!(harness.used().await, 1);
    assert_eq!(harness.server.seen(), 0);
    harness.close().await;
}
