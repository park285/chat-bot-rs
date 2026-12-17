use std::future::Future;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};

use super::super::ClaimLocks;

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn uncontended_lock_is_acquired_and_released() {
    let locks = ClaimLocks::default();
    let mut acquire = pin!(locks.lock("claim-a"));
    let Poll::Ready(held) = poll_once(acquire.as_mut()) else {
        panic!("uncontended lock must be acquired immediately");
    };
    assert_eq!(locks.contenders("claim-a"), 1);
    drop(held);
    assert_eq!(locks.contenders("claim-a"), 0);
}

#[test]
fn second_claimant_waits_until_the_first_releases() {
    let locks = ClaimLocks::default();
    let Poll::Ready(first) = poll_once(pin!(locks.lock("claim-a"))) else {
        panic!("first claimant acquires");
    };
    let mut second = pin!(locks.lock("claim-a"));
    assert!(poll_once(second.as_mut()).is_pending());
    assert!(poll_once(second.as_mut()).is_pending());
    assert_eq!(locks.contenders("claim-a"), 2);
    drop(first);
    let Poll::Ready(second) = poll_once(second.as_mut()) else {
        panic!("second claimant acquires after release");
    };
    assert_eq!(locks.contenders("claim-a"), 1);
    drop(second);
    assert_eq!(locks.contenders("claim-a"), 0);
}

#[test]
fn different_claims_do_not_contend() {
    let locks = ClaimLocks::default();
    let Poll::Ready(first) = poll_once(pin!(locks.lock("claim-a"))) else {
        panic!("claim-a acquires");
    };
    let Poll::Ready(other) = poll_once(pin!(locks.lock("claim-b"))) else {
        panic!("claim-b must not wait for claim-a");
    };
    assert_eq!(
        (locks.contenders("claim-a"), locks.contenders("claim-b")),
        (1, 1)
    );
    drop((first, other));
    assert_eq!(
        (locks.contenders("claim-a"), locks.contenders("claim-b")),
        (0, 0)
    );
}

#[test]
fn cancelled_waiter_gives_up_its_slot_and_entry_expires() {
    let locks = ClaimLocks::default();
    let Poll::Ready(first) = poll_once(pin!(locks.lock("claim-a"))) else {
        panic!("first claimant acquires");
    };
    {
        let mut waiter = pin!(locks.lock("claim-a"));
        assert!(poll_once(waiter.as_mut()).is_pending());
        assert_eq!(locks.contenders("claim-a"), 2);
    }
    assert_eq!(locks.contenders("claim-a"), 1);
    drop(first);
    assert_eq!(locks.contenders("claim-a"), 0);
    let Poll::Ready(again) = poll_once(pin!(locks.lock("claim-a"))) else {
        panic!("released lock is reacquired immediately");
    };
    drop(again);
    assert_eq!(locks.contenders("claim-a"), 0);
}

#[test]
fn unpolled_waiter_dropped_before_registration_leaves_no_entry() {
    let locks = ClaimLocks::default();
    drop(locks.lock("claim-a"));
    assert_eq!(locks.contenders("claim-a"), 0);
}
