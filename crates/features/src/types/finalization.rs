use std::cell::Cell;
use std::future::{Future, poll_fn};
use std::mem::DropGuard;
use std::pin::pin;
use std::task::Poll;

use chatbot_inbox::Outcome;
use tokio::time::{Instant, timeout_at};

pub struct Finalization {
    deadline: Instant,
    writes: Cell<usize>,
}

tokio::task_local! {
    static SETTLEMENT: Finalization;
}

impl Finalization {
    pub fn deadline() -> Option<Instant> {
        SETTLEMENT.try_with(|state| state.deadline).ok()
    }

    pub async fn commit<T>(write: impl Future<Output = T>) -> T {
        let _active = SETTLEMENT.try_with(|state| {
            state.writes.update(|writes| writes + 1);
            DropGuard::new((), |()| {
                SETTLEMENT
                    .try_with(|state| state.writes.update(|writes| writes - 1))
                    .ok();
            })
        });
        write.await
    }

    fn writing() -> bool {
        SETTLEMENT.with(|state| state.writes.get() > 0)
    }

    pub async fn run(deadline: Instant, work: impl Future<Output = Outcome>) -> Option<Outcome> {
        let state = Self {
            deadline,
            writes: Cell::new(0),
        };
        SETTLEMENT
            .scope(state, async move {
                let mut work = pin!(work);
                if let Ok(result) = timeout_at(deadline, &mut work).await {
                    return Some(result);
                }
                if !Self::writing() {
                    return None;
                }
                poll_fn(|cx| match work.as_mut().poll(cx) {
                    Poll::Pending if !Self::writing() => Poll::Ready(None),
                    next => next.map(Some),
                })
                .await
            })
            .await
    }
}
