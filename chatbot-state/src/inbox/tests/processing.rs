use std::time::Duration;

use tokio::sync::oneshot;

use crate::inbox::processing::Finish;
use crate::inbox::{Outcome, Processing};

async fn settle(processing: &Processing, parent: Outcome) -> Outcome {
    match processing.finish_parent(parent) {
        Finish::Done(outcome) => outcome,
        Finish::Join(children) => processing.join(children).await,
    }
}

fn child(processing: &Processing) -> oneshot::Sender<Outcome> {
    let (finish, child) = oneshot::channel();
    processing.defer(child);
    finish
}

#[tokio::test]
async fn synchronous_failure_is_reported() {
    let processing = Processing::default();
    processing.report(Outcome::Failed);
    assert_eq!(settle(&processing, Outcome::Success).await, Outcome::Failed);
}

#[tokio::test]
async fn child_rejection_overrides_parent_success() {
    let processing = Processing::default();
    child(&processing).send(Outcome::Rejected).ok();
    assert_eq!(
        settle(&processing, Outcome::Success).await,
        Outcome::Rejected
    );
}

#[tokio::test]
async fn failure_wins_over_child_rejection() {
    let processing = Processing::default();
    let finish = child(&processing);
    processing.report(Outcome::Failed);
    finish.send(Outcome::Rejected).ok();
    assert_eq!(settle(&processing, Outcome::Success).await, Outcome::Failed);
}

#[tokio::test]
async fn permanent_failure_wins_over_retryable_failure() {
    let processing = Processing::default();
    processing.report(Outcome::Failed);
    child(&processing).send(Outcome::Permanent).ok();
    assert_eq!(
        settle(&processing, Outcome::Success).await,
        Outcome::Permanent
    );
}

#[tokio::test]
async fn unknown_waits_for_join_and_dominates_failure() {
    let processing = Processing::default();
    let first = child(&processing);
    let second = child(&processing);
    let Finish::Join(children) = processing.finish_parent(Outcome::Success) else {
        panic!("tracked children must be joined");
    };
    let joining = processing.clone();
    let mut joined = tokio::spawn(async move { joining.join(children).await });
    first.send(Outcome::Unknown).ok();
    let early = tokio::time::timeout(Duration::from_millis(20), &mut joined).await;
    assert!(early.is_err(), "joined before every child finished");
    second.send(Outcome::Failed).ok();
    assert_eq!(joined.await.expect("join children"), Outcome::Unknown);
}

#[tokio::test]
async fn dropped_child_is_outcome_unknown() {
    let processing = Processing::default();
    drop(child(&processing));
    assert_eq!(
        settle(&processing, Outcome::Success).await,
        Outcome::Unknown
    );
}

#[tokio::test]
async fn registration_survives_an_aborted_handler() {
    let processing = Processing::default();
    let (sender, finish) = oneshot::channel();
    let registering = processing.clone();
    let handler = tokio::spawn(async move {
        sender.send(child(&registering)).ok();
        std::future::pending::<()>().await;
    });
    let finish = finish.await.expect("child registered");
    handler.abort();
    assert!(handler.await.expect_err("aborted handler").is_cancelled());
    finish.send(Outcome::Success).ok();
    assert_eq!(
        settle(&processing, Outcome::Timeout).await,
        Outcome::Timeout
    );
}

#[tokio::test]
async fn children_registered_while_joining_are_dropped() {
    let processing = Processing::default();
    let first = child(&processing);
    let Finish::Join(children) = processing.finish_parent(Outcome::Success) else {
        panic!("tracked children must be joined");
    };
    let late = child(&processing);
    assert!(late.is_closed(), "a sealed tracker must drop late children");
    first.send(Outcome::Success).ok();
    assert_eq!(processing.join(children).await, Outcome::Success);
}

#[tokio::test]
async fn sealed_tracker_ignores_late_children_and_reports() {
    let processing = Processing::default();
    assert_eq!(
        settle(&processing, Outcome::Success).await,
        Outcome::Success
    );
    let late = child(&processing);
    assert!(late.is_closed(), "a sealed tracker must drop late children");
    processing.report(Outcome::Failed);
    assert_eq!(
        settle(&processing, Outcome::Success).await,
        Outcome::Success
    );
}
