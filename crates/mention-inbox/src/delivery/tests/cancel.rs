use std::future::{Future, pending, poll_fn};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, SystemTime};

use chatbot_media::profile::{HistoryEntry, Lookup, LookupError, Member, NicknameMatch};
use tokio::sync::Notify;

use super::super::{
    ClaimLocks, Controller, DigestSender, Disposition, MAX_CONCURRENT_RENDERS, Store,
};
use super::{FakeIris, Fixture, Names, guard, permanent, retryable, returning};
use crate::{Claim, Digest, Error, Item, SendFailure, SendResult, StateRepository};
use chatbot_features::irisreply::TransportError;
use chatbot_features::irisreply::{DeliveryError, DeliveryOutcome, Sender, TextReply};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Before,
    During,
    After,
    Fail,
}

struct Gate {
    stop_at: usize,
    cut: Cut,
    calls: Mutex<Vec<&'static str>>,
    reached: Notify,
}

impl Gate {
    fn new(stop_at: usize, cut: Cut) -> Arc<Self> {
        Arc::new(Self {
            stop_at,
            cut,
            calls: Mutex::default(),
            reached: Notify::new(),
        })
    }

    fn open() -> Arc<Self> {
        Self::new(usize::MAX, Cut::Before)
    }

    fn calls(&self) -> Vec<&'static str> {
        guard(&self.calls).clone()
    }

    fn arrive(&self, label: &'static str) -> Option<Cut> {
        let mut calls = guard(&self.calls);
        calls.push(label);
        (calls.len() == self.stop_at).then_some(self.cut)
    }

    async fn pass<T>(
        &self,
        label: &'static str,
        call: impl Future<Output = T>,
        fail: fn() -> T,
    ) -> T {
        let Some(cut) = self.arrive(label) else {
            return call.await;
        };
        let mut call = pin!(call);
        match cut {
            Cut::Fail => return fail(),
            Cut::Before => {}
            Cut::During => {
                poll_fn(|context| {
                    let _ = call.as_mut().poll(context);
                    Poll::Ready(())
                })
                .await;
            }
            Cut::After => {
                call.as_mut().await;
            }
        }
        self.reached.notify_one();
        pending().await
    }
}

fn unavailable<T>() -> Result<T, Error> {
    Err(Error::Unavailable(sqlitedb::Error::Deadline))
}

struct GatedStore {
    inner: StateRepository,
    gate: Arc<Gate>,
}

impl Store for GatedStore {
    fn claim_locks(&self) -> ClaimLocks {
        self.inner.claim_locks()
    }

    async fn load_active_claim(&self, room_id: &str, target: &str) -> Result<Option<Claim>, Error> {
        let call = self.inner.load_active_claim(room_id, target);
        self.gate.pass("load_active_claim", call, unavailable).await
    }

    async fn list_claim_items(&self, claim_id: &str) -> Result<Vec<Item>, Error> {
        let call = self.inner.list_claim_items(claim_id);
        self.gate.pass("list_claim_items", call, unavailable).await
    }

    async fn prepare_claim(&self, claim_id: &str, digest: Digest) -> Result<Claim, Error> {
        let call = self.inner.prepare_claim(claim_id, digest);
        self.gate.pass("prepare_claim", call, unavailable).await
    }

    async fn record_delivery_start(&self, claim_id: &str, at: SystemTime) -> Result<bool, Error> {
        let call = self.inner.record_delivery_start(claim_id, at);
        self.gate
            .pass("record_delivery_start", call, unavailable)
            .await
    }

    async fn complete_claim(&self, claim_id: &str, at: SystemTime) -> Result<(), Error> {
        let call = self.inner.complete_claim(claim_id, at);
        self.gate.pass("complete_claim", call, unavailable).await
    }

    async fn fail_claim(&self, claim_id: &str, at: SystemTime) -> Result<(), Error> {
        let call = self.inner.fail_claim(claim_id, at);
        self.gate.pass("fail_claim", call, unavailable).await
    }

    async fn record_send_failure(
        &self,
        claim_id: &str,
        at: SystemTime,
    ) -> Result<Option<SendFailure>, Error> {
        let call = self.inner.record_send_failure(claim_id, at);
        self.gate
            .pass("record_send_failure", call, unavailable)
            .await
    }
}

struct GatedSender {
    inner: Sender<FakeIris>,
    gate: Arc<Gate>,
}

impl DigestSender for GatedSender {
    async fn send_digest(&self, reply: &TextReply) -> Result<DeliveryOutcome, DeliveryError> {
        let call = self.inner.send_digest(reply);
        let fail = || Err(DeliveryError::Admission(retryable()));
        self.gate.pass("send_digest", call, fail).await
    }
}

struct GatedLookup {
    inner: Names,
    gate: Arc<Gate>,
}

impl Lookup for GatedLookup {
    async fn profile_image(&self, room_id: &str, user_id: &str) -> Result<String, LookupError> {
        self.inner.profile_image(room_id, user_id).await
    }

    async fn members(&self, room_id: &str) -> Result<Vec<Member>, LookupError> {
        self.inner.members(room_id).await
    }

    async fn members_by_user_id(
        &self,
        room_id: &str,
        user_ids: &[String],
    ) -> Result<Vec<Member>, LookupError> {
        let call = self.inner.members_by_user_id(room_id, user_ids);
        let fail = || Err(LookupError::SearchIncomplete);
        self.gate.pass("members_by_user_id", call, fail).await
    }

    async fn nickname_history(
        &self,
        room_id: &str,
        user_id: &str,
        limit: std::num::NonZeroUsize,
    ) -> Result<Vec<HistoryEntry>, LookupError> {
        self.inner.nickname_history(room_id, user_id, limit).await
    }

    async fn search_nickname_exact(
        &self,
        room_id: &str,
        nickname: &str,
    ) -> Result<Vec<NicknameMatch>, LookupError> {
        self.inner.search_nickname_exact(room_id, nickname).await
    }
}

type Gated = Controller<GatedStore, GatedSender, GatedLookup>;

fn gated(fixture: &Fixture, gate: &Arc<Gate>) -> Gated {
    let store = GatedStore {
        inner: fixture.repository(),
        gate: Arc::clone(gate),
    };
    let sender = GatedSender {
        inner: Sender::new(fixture.iris.clone()),
        gate: Arc::clone(gate),
    };
    let lookup = GatedLookup {
        inner: Names::with(&[("10", "알파")]),
        gate: Arc::clone(gate),
    };
    Controller::new(fixture.deps(store, sender, Some(lookup)))
}

async fn interrupted(controller: &Gated, gate: &Gate) -> bool {
    let message = returning();
    tokio::select! {
        biased;
        () = gate.reached.notified() => true,
        _ = controller.handle_return(&message, None) => false,
    }
}

async fn cancel_at(stop_at: usize, cut: Cut) -> Option<&'static str> {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    let gate = Gate::new(stop_at, cut);
    let stopped = interrupted(&gated(&fixture, &gate), &gate).await;
    let resumed = gated(&fixture, &Gate::open());
    assert_eq!(
        resumed.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    fixture.assert_delivered_once(&claim).await;
    fixture.close().await;
    stopped.then(|| gate.calls()[stop_at - 1])
}

const AWAIT_POINTS: [&str; 8] = [
    "load_active_claim",
    "load_active_claim",
    "list_claim_items",
    "members_by_user_id",
    "prepare_claim",
    "record_delivery_start",
    "send_digest",
    "complete_claim",
];

#[tokio::test(start_paused = true)]
async fn cancellation_at_every_await_point_delivers_exactly_once() {
    for cut in [Cut::Before, Cut::During, Cut::After] {
        let mut reached = Vec::new();
        for stop_at in 1..=AWAIT_POINTS.len() + 1 {
            match cancel_at(stop_at, cut).await {
                Some(label) => reached.push(label),
                None => break,
            }
        }
        assert_eq!(reached, AWAIT_POINTS, "{cut:?}");
    }
}

async fn settled_state(fixture: &Fixture, claim: &str) -> String {
    let state = fixture.claim_row(claim).await.expect("claim").state;
    let visible = fixture.iris.visible().len();
    assert_eq!(visible, usize::from(state == "delivered"), "{state}");
    if state == "delivered" {
        fixture.assert_delivered_once(claim).await;
    }
    state
}

async fn cancel_failure_path(failure: fn() -> TransportError, cut: Cut) -> String {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    fixture.iris.fail_next((0..7).map(|_| failure()));
    let gate = Gate::new(AWAIT_POINTS.len(), cut);
    assert!(interrupted(&gated(&fixture, &gate), &gate).await);
    let label = gate.calls()[AWAIT_POINTS.len() - 1];
    let resumed = gated(&fixture, &Gate::open());
    resumed.handle_return(&returning(), None).await;
    let state = settled_state(&fixture, &claim).await;
    fixture.close().await;
    format!("{label}:{state}")
}

type FailureCase = (fn() -> TransportError, Cut, &'static str);

#[tokio::test(start_paused = true)]
async fn cancellation_on_failure_paths_never_duplicates_or_strands() {
    let cases: [FailureCase; 6] = [
        (retryable, Cut::Before, "record_send_failure:delivered"),
        (retryable, Cut::During, "record_send_failure:delivered"),
        (retryable, Cut::After, "record_send_failure:delivered"),
        (permanent, Cut::Before, "fail_claim:failed"),
        (permanent, Cut::During, "fail_claim:failed"),
        (permanent, Cut::After, "fail_claim:failed"),
    ];
    for (failure, cut, want) in cases {
        assert_eq!(cancel_failure_path(failure, cut).await, want, "{cut:?}");
    }
}

async fn fail_at(stop_at: usize) -> (Disposition, Vec<SendResult>) {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    let gate = Gate::new(stop_at, Cut::Fail);
    let first = gated(&fixture, &gate)
        .handle_return(&returning(), None)
        .await;
    let observed = fixture.metrics.sends();
    let resumed = gated(&fixture, &Gate::open());
    for _ in 0..2 {
        resumed.handle_return(&returning(), None).await;
    }
    fixture.assert_delivered_once(&claim).await;
    fixture.close().await;
    (first, observed)
}

#[tokio::test(start_paused = true)]
async fn injected_failures_are_retried_or_resolved_without_loss() {
    let retry = (Disposition::RetryLater, vec![SendResult::Retryable]);
    let delivered = (Disposition::Continue, vec![SendResult::Success]);
    let send_failed = (Disposition::Continue, vec![SendResult::Retryable]);
    let expected = [
        retry.clone(),
        retry.clone(),
        retry.clone(),
        delivered,
        retry.clone(),
        retry.clone(),
        send_failed,
        retry,
    ];
    for (index, want) in expected.into_iter().enumerate() {
        assert_eq!(fail_at(index + 1).await, want, "{}", AWAIT_POINTS[index]);
    }
}

#[tokio::test(start_paused = true)]
async fn prepare_failure_after_the_prepare_window_fails_permanently() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture
        .exec("UPDATE mention_digest_claims SET created_at = created_at - 2 * 3600 * 1000")
        .await;
    let gate = Gate::new(3, Cut::Fail);
    let controller = gated(&fixture, &gate);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_eq!(gate.calls()[2..], ["list_claim_items", "fail_claim"]);
    let row = fixture.claim_row(&claim).await.expect("claim");
    assert_eq!(row.state, "failed");
    assert_eq!(fixture.metrics.sends(), [SendResult::Permanent]);
    fixture.close().await;
}

#[tokio::test(start_paused = true)]
async fn unresolved_permanent_failure_asks_for_redelivery() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.fail_next([permanent()]);
    let gate = Gate::new(8, Cut::Fail);
    let controller = gated(&fixture, &gate);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::RetryLater
    );
    assert_eq!(gate.calls()[6..], ["send_digest", "fail_claim"]);
    assert_eq!(fixture.metrics.sends(), [SendResult::Retryable]);
    let row = fixture.claim_row(&claim).await.expect("claim");
    assert_eq!(
        (row.state.as_str(), row.attempts, row.started),
        ("ready", 0, true)
    );
    fixture.close().await;
}

async fn poll_until<F: Future + Unpin>(future: &mut F, done: impl Fn() -> bool) {
    while !done() {
        tokio::select! {
            biased;
            _ = &mut *future => panic!("delivery finished while it should be parked"),
            () = tokio::time::sleep(Duration::from_millis(1)) => {}
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancelled_lock_waiter_leaves_delivery_to_the_next_return() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let controller = fixture.controller(None);
    let held = controller.locks.lock(&claim).await;
    let message = returning();
    let mut waiting = Box::pin(controller.handle_return(&message, None));
    poll_until(&mut waiting, || controller.locks.contenders(&claim) == 2).await;
    drop(waiting);
    assert_eq!(controller.locks.contenders(&claim), 1);
    drop(held);
    assert_eq!(controller.locks.contenders(&claim), 0);
    assert_eq!(fixture.iris.attempts(), Vec::new());
    controller.handle_return(&returning(), None).await;
    fixture.assert_delivered_once(&claim).await;
    fixture.close().await;
}

#[tokio::test(start_paused = true)]
async fn cancellation_while_waiting_for_a_render_slot_records_no_attempt() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let controller = fixture.controller(None);
    let permits = u32::try_from(MAX_CONCURRENT_RENDERS).expect("permits");
    let slots = Arc::clone(&controller.renders)
        .acquire_many_owned(permits)
        .await
        .expect("render permits");
    let message = returning();
    let mut parked = Box::pin(controller.handle_return(&message, None));
    for _ in 0..64 {
        tokio::select! {
            biased;
            _ = &mut parked => panic!("render slot was free"),
            () = tokio::time::sleep(Duration::from_millis(1)) => {}
        }
    }
    drop(parked);
    drop(slots);
    let row = fixture.claim_row(&claim).await.expect("claim");
    assert_eq!((row.state.as_str(), row.started), ("ready", false));
    controller.handle_return(&returning(), None).await;
    fixture.assert_delivered_once(&claim).await;
    assert!(fixture.claim_row(&claim).await.expect("claim").started);
    fixture.close().await;
}
