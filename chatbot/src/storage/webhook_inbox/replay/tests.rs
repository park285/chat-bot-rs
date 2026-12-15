use std::sync::Arc;
use std::time::Duration;

use iris_client::webhook::SetOnceNonceStore;

use super::ReplayStore;
use crate::tests::support::TempState;

const WINDOW: Duration = Duration::from_secs(60);

async fn poll_queued(future: &mut (impl Future + Unpin)) {
    tokio::select! {
        biased;
        _ = future => panic!("writer is held"),
        () = std::future::ready(()) => {}
    }
}

#[tokio::test]
async fn fully_canceled_batch_releases_its_waiter_before_the_writer_is_free() {
    let state = TempState::open().await;
    let store = ReplayStore::new(Arc::clone(&state.db), WINDOW);
    let release = state.hold_writer().await;
    let mut check = Box::pin(store.is_duplicate("discard", WINDOW));
    poll_queued(&mut check).await;
    tokio::task::yield_now().await;
    let batch = store.pending.lock().expect("batch").clone();
    assert!(batch.strong_count() > 0);
    drop(check);
    let retired = tokio::time::timeout(Duration::from_secs(2), async {
        while batch.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    release.send(()).expect("release");
    retired.expect("a canceled batch cannot keep a writer slot");
    assert!(
        !store
            .is_duplicate("discard", WINDOW)
            .await
            .expect("live write")
    );
    state.close().await;
}

#[tokio::test]
async fn a_later_nonce_keeps_its_own_deadline_when_the_first_waiter_expires() {
    let state = TempState::open().await;
    let store = ReplayStore::new(Arc::clone(&state.db), Duration::from_secs(10));
    let release = state.hold_writer().await;
    let mut first = Box::pin(store.is_duplicate("early", WINDOW));
    let mut second = Box::pin(store.is_duplicate("later", WINDOW));
    tokio::time::pause();
    poll_queued(&mut first).await;
    let early = store.pending.lock().expect("initial batch").clone();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    poll_queued(&mut second).await;
    assert!(early.ptr_eq(&store.pending.lock().expect("same batch")));
    tokio::time::advance(Duration::from_secs(6)).await;
    assert!(first.await.is_err());
    poll_queued(&mut second).await;
    tokio::time::resume();
    release.send(()).expect("release");
    assert!(!second.await.expect("still live"));
    assert!(
        store
            .is_duplicate("later", WINDOW)
            .await
            .expect("persisted")
    );
    assert!(
        !store
            .is_duplicate("early", WINDOW)
            .await
            .expect("unwritten")
    );
    state.close().await;
}

#[tokio::test]
async fn closing_waits_for_a_previously_admitted_batch_and_rejects_new_checks() {
    let state = TempState::open().await;
    let store = ReplayStore::new(Arc::clone(&state.db), WINDOW);
    let release = state.hold_writer().await;
    let mut check = Box::pin(store.is_duplicate("accepted", WINDOW));
    poll_queued(&mut check).await;
    let db = Arc::clone(&state.db);
    let mut close = Box::pin(db.close());
    poll_queued(&mut close).await;
    assert!(store.is_duplicate("late", WINDOW).await.is_err());
    release.send(()).expect("release");
    assert!(!check.await.expect("admitted"));
    close.await.expect("close");
    let reopened = state.reopen().await;
    let entries = reopened
        .read(|connection| {
            let n = connection.query_row("SELECT count(*) FROM iris_nonce", [], |r| {
                r.get::<_, i64>(0)
            })?;
            Ok::<_, sqlitedb::Error>(n)
        })
        .await
        .expect("count");
    assert_eq!(entries, 1);
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn an_expired_batch_cannot_resubmit_after_database_shutdown_begins() {
    let state = TempState::open().await;
    let store = ReplayStore::new(Arc::clone(&state.db), Duration::from_secs(10));
    let release = state.hold_writer().await;
    let mut first = Box::pin(store.is_duplicate("expired", WINDOW));
    let mut second = Box::pin(store.is_duplicate("follower", WINDOW));
    tokio::time::pause();
    poll_queued(&mut first).await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    poll_queued(&mut second).await;
    let mut close = Box::pin(state.db.close());
    poll_queued(&mut close).await;
    tokio::time::advance(Duration::from_secs(6)).await;
    assert!(first.await.is_err());
    assert!(second.await.is_err());
    tokio::time::resume();
    release.send(()).expect("release");
    close.await.expect("close");
    let reopened = Arc::new(state.reopen().await);
    let new_store = ReplayStore::new(Arc::clone(&reopened), WINDOW);
    for key in ["expired", "follower"] {
        assert!(
            !new_store
                .is_duplicate(key, WINDOW)
                .await
                .expect("unwritten")
        );
    }
    reopened.close().await.expect("done");
}
