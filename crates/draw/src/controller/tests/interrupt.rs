use std::pin::pin;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chatbot_inbox::Outcome;
use chatbot_openaicompat::fixture::{Reply, stream_headers};
use tokio::time::Instant;

use super::{Fake, Harness, LIMIT, locked};
use crate::controller::Base;
use crate::tests::support::{BRIEF, empty_image_reply, grounding_reply, image_reply};
use chatbot_features::types::{Finalization, JobOutcome};

#[tokio::test]
async fn interruptions_before_the_provider_call_are_refunded() {
    let harness = Harness::new(vec![Reply::Stall(stream_headers())]).await;
    harness.submit(Base::Previous).await;
    let grounding = || harness.server.seen() == 1;
    let settled = harness.interrupt_when(grounding, JobOutcome::Timeout).await;
    assert_eq!(settled, Outcome::Timeout);
    assert_eq!(
        harness.replies(),
        ["accepted", "failed", &format!("remaining {LIMIT}/{LIMIT}")]
    );
    assert_eq!(harness.used().await, 0);
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.close().await;
}

#[tokio::test]
async fn interruptions_after_the_provider_start_stay_unknown() {
    let replies = vec![grounding_reply(1, BRIEF), Reply::Stall(stream_headers())];
    let harness = Harness::new(replies).await;
    harness.submit(Base::Previous).await;
    let generating = || harness.server.seen() == 2;
    let settled = harness
        .interrupt_when(generating, JobOutcome::Timeout)
        .await;
    assert_eq!(settled, Outcome::Unknown);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "unknown",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    assert_eq!(harness.used().await, 1);
    harness.close().await;
}

#[tokio::test]
async fn delivered_images_settle_as_handled_after_a_timeout() {
    let fake = Fake::default();
    fake.hang_finalize.store(true, Ordering::SeqCst);
    let harness = Harness::with(vec![grounding_reply(1, BRIEF), image_reply()], fake).await;
    harness.submit(Base::Previous).await;
    let remembering = || !locked(&harness.fake().finalized).is_empty();
    let settled = harness
        .interrupt_when(remembering, JobOutcome::Timeout)
        .await;
    assert_eq!(settled, Outcome::Success);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "mention",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    assert_eq!(locked(&harness.fake().images).len(), 1);
    let editable = harness
        .controller
        .parts
        .states
        .get(&super::context())
        .await
        .expect("editable state");
    assert!(
        editable.is_some(),
        "a delayed session write must not lose the edit base"
    );
    assert_eq!(harness.used().await, 1);
    harness.close().await;
}

#[tokio::test]
async fn stale_jobs_are_refunded_with_a_failure_notice() {
    let harness = Harness::new(Vec::new()).await;
    harness.submit(Base::Previous).await;
    let (meta, job) = harness.take_job();
    let settled = (job.settle)(meta, JobOutcome::Stale).await;
    assert_eq!(settled, Outcome::Stale);
    assert_eq!(harness.replies(), ["failed"]);
    assert_eq!(harness.used().await, 0);
    harness.close().await;
}

#[tokio::test]
async fn delivered_image_with_claim_lost_skips_unknown_notice() {
    let harness = Harness::new(vec![grounding_reply(1, BRIEF), image_reply()]).await;
    harness.submit(Base::Previous).await;
    let (meta, job) = harness.take_job();
    (job.run)(meta.clone()).await;
    harness
        .state
        .exec(
            "UPDATE draw_operations SET claim_expires_at = 0",
            Vec::new(),
        )
        .await
        .expect("expire draw claim");
    let settled = (job.settle)(meta, JobOutcome::Success).await;
    assert_eq!(settled, Outcome::Unknown);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "mention",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    assert_eq!(harness.used().await, 1);
    harness.close().await;
}

#[tokio::test]
async fn started_shutdown_skips_remaining_notice_and_refunds() {
    let harness = Harness::new(vec![Reply::Stall(stream_headers())]).await;
    harness.submit(Base::Previous).await;
    let grounding = || harness.server.seen() == 1;
    let settled = harness
        .interrupt_when(grounding, JobOutcome::Shutdown)
        .await;
    assert_eq!(settled, Outcome::Shutdown);
    assert_eq!(harness.replies(), ["accepted"]);
    assert_eq!(harness.used().await, 0);
    harness.close().await;
}

#[tokio::test]
async fn a_lost_reservation_cannot_start_web_grounding() {
    let harness = Harness::new(vec![grounding_reply(1, BRIEF)]).await;
    harness.submit(Base::Previous).await;
    harness.state.exec("UPDATE draw_operations SET created_at=created_at-300000, updated_at=updated_at-300000, claim_expires_at=claim_expires_at-300000",vec![]).await.expect("expire reservation");
    harness.complete().await;
    assert_eq!(harness.server.seen(), 0);
    assert_eq!(harness.used().await, 0);
    harness.close().await;
}

#[tokio::test]
async fn a_swept_reservation_cannot_announce_the_pre_refund_balance() {
    let harness = Harness::new(Vec::new()).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.used().await, 1);
    harness
        .state
        .exec(
            "UPDATE draw_operations SET claim_expires_at = 0",
            Vec::new(),
        )
        .await
        .expect("expire reservation");
    let expired = chatbot_quota::expire_due_draw_claims(&harness.state.db, 1, None)
        .await
        .expect("sweep reservation");
    assert_eq!(expired, 1);
    assert_eq!(harness.used().await, 0);
    assert_eq!(harness.complete().await, Outcome::Unknown);
    assert_eq!(harness.replies(), ["accepted", "unknown"]);
    assert_eq!(harness.server.seen(), 0);
    assert_eq!(harness.used().await, 0);
    harness.close().await;
}

#[tokio::test]
async fn cancellation_while_waiting_for_the_start_write_refunds_the_unsent_request() {
    use chatbot_features::types::ImageDownloadResult;
    use chatbot_media::ImageSource;
    let fake = Fake::default();
    *locked(&fake.upload) = Some(Ok(ImageDownloadResult {
        data: b"GIF89a".to_vec().into(),
        mime_type: "image/gif".into(),
    }));
    let harness = Harness::with(vec![], fake).await;
    let upload = ImageSource::url("https://example.invalid/fixture.gif").expect("url");
    harness.submit(Base::Upload(upload)).await;
    let (meta, job) = harness.take_job();
    let writer = harness.state.hold_writer().await;
    let mut run = (job.run)(meta.clone());
    tokio::select! {
        biased;
        ()=&mut run=>panic!("writer must block provider start"),
        ()=std::future::ready(())=>{}
    }
    assert_eq!(harness.replies(), ["edit accepted"]);
    drop(run);
    writer.send(()).expect("unblock writer");
    assert_eq!(
        (job.settle)(meta, JobOutcome::Canceled).await,
        Outcome::Canceled
    );
    assert_eq!(harness.server.seen(), 0);
    assert_eq!(harness.used().await, 0);
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.close().await;
}

#[tokio::test]
async fn a_charged_failure_with_no_time_left_for_its_notice_is_reported_as_permanent() {
    let charged = vec![grounding_reply(1, BRIEF), empty_image_reply()];
    let refunded = vec![grounding_reply(0, BRIEF)];
    for (replies, used, expected) in [
        (charged, 1, Outcome::Permanent),
        (refunded, 0, Outcome::Success),
    ] {
        let harness = Harness::new(replies).await;
        harness.submit(Base::Previous).await;
        let (meta, job) = harness.take_job();
        (job.run)(meta.clone()).await;
        let deadline = Instant::now() + Duration::from_secs(30);
        let settle = (job.settle)(meta, JobOutcome::Success);
        let mut settling = pin!(Finalization::run(deadline, settle));
        tokio::select! {
            biased;
            _ = &mut settling => panic!("the ledger write must be pending"),
            () = std::future::ready(()) => {}
        }
        harness
            .state
            .exec(
                "UPDATE draw_operations SET updated_at = updated_at",
                Vec::new(),
            )
            .await
            .expect("the writer is free only after the ledger write");
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        assert_eq!(settling.await, Some(expected));
        tokio::time::resume();
        assert_eq!(harness.replies(), ["accepted"]);
        assert_eq!(harness.used().await, used);
        harness.close().await;
    }
}
