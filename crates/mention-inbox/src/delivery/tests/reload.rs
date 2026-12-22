use std::collections::VecDeque;
use std::future::{Future, ready};
use std::sync::Mutex;
use std::time::SystemTime;

use super::super::{ClaimLocks, Controller, Disposition, MAX_CLAIM_RELOADS, Store};
use super::{Fixture, Names, guard, returning, sample_claim};
use crate::{Claim, Digest, Error, Item, SendFailure, SendResult};
use chatbot_features::irisreply::Sender;

struct Shifting {
    claims: Mutex<VecDeque<Option<Claim>>>,
    loads: Mutex<usize>,
}

impl Shifting {
    fn new(ids: impl IntoIterator<Item = Option<&'static str>>) -> Self {
        let claims = ids
            .into_iter()
            .map(|id| {
                id.map(|id| Claim {
                    id: id.to_owned(),
                    ..sample_claim()
                })
            })
            .collect();
        Self {
            claims: Mutex::new(claims),
            loads: Mutex::new(0),
        }
    }

    fn loads(&self) -> usize {
        *guard(&self.loads)
    }
}

fn unused<T: Send>() -> impl Future<Output = Result<T, Error>> + Send {
    ready(Err(Error::ClaimNotFound))
}

impl Store for Shifting {
    fn claim_locks(&self) -> ClaimLocks {
        ClaimLocks::default()
    }

    fn load_active_claim(
        &self,
        _: &str,
        _: &str,
    ) -> impl Future<Output = Result<Option<Claim>, Error>> + Send {
        let index = {
            let mut loads = guard(&self.loads);
            *loads += 1;
            *loads
        };
        let next = guard(&self.claims).pop_front();
        ready(Ok(next.unwrap_or_else(|| {
            Some(Claim {
                id: format!("claim-{index}"),
                ..sample_claim()
            })
        })))
    }

    fn list_claim_items(&self, _: &str) -> impl Future<Output = Result<Vec<Item>, Error>> + Send {
        unused()
    }

    fn prepare_claim(
        &self,
        _: &str,
        _: Digest,
    ) -> impl Future<Output = Result<Claim, Error>> + Send {
        unused()
    }

    fn record_delivery_start(
        &self,
        _: &str,
        _: SystemTime,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        unused()
    }

    fn complete_claim(
        &self,
        _: &str,
        _: SystemTime,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        unused()
    }

    fn fail_claim(&self, _: &str, _: SystemTime) -> impl Future<Output = Result<(), Error>> + Send {
        unused()
    }

    fn record_send_failure(
        &self,
        _: &str,
        _: SystemTime,
    ) -> impl Future<Output = Result<Option<SendFailure>, Error>> + Send {
        unused()
    }
}

#[tokio::test]
async fn a_claim_replaced_under_the_lock_is_reloaded() {
    let fixture = Fixture::open().await;
    let store = Shifting::new([Some("claim-a"), Some("claim-b"), None]);
    let sender = Sender::new(fixture.iris.clone());
    let controller = Controller::new(fixture.deps(store, sender, None::<Names>));
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_eq!(controller.deps.store.loads(), 3);
    assert_eq!(fixture.metrics.sends(), Vec::new());
    fixture.close().await;
}

#[tokio::test]
async fn endlessly_replaced_claims_stop_after_the_reload_budget() {
    let fixture = Fixture::open().await;
    let store = Shifting::new([]);
    let sender = Sender::new(fixture.iris.clone());
    let controller = Controller::new(fixture.deps(store, sender, None::<Names>));
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::RetryLater
    );
    assert_eq!(controller.deps.store.loads(), MAX_CLAIM_RELOADS * 2);
    assert_eq!(fixture.metrics.sends(), [SendResult::Retryable]);
    assert_eq!(controller.locks.contenders("claim-1"), 0);
    fixture.close().await;
}
