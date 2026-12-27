use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chatbot_features::questionhelp::Help;
use chatbot_inbox::Outcome;
use chatbot_state::testsupport::TempState;
use chatbot_state::testsupport::logs::Logs;

use super::{Gate, deliver_help};
use crate::commands::help::CardGate;
use crate::tests::{Replies, Transport, counter, meta, replies, sent};

const THROTTLED: &str = "chat_bot_question_help_cards_throttled_total";
const USAGE: &str = "chat_bot_bot_usage_replies_total";
const LIMIT_FAILED: &str = "question_help_card_limit_failed";

struct Unavailable;

impl CardGate for Unavailable {
    type Error = std::io::Error;

    fn allow(&self, _: &str, _: &str) -> impl Future<Output = Result<bool, Self::Error>> {
        std::future::ready(Err(std::io::Error::other("reservation unavailable")))
    }
}

async fn plaintext(state: &TempState, gate: &impl CardGate, throttled: u64) {
    let replies = replies(Transport::default());
    let outcome = deliver_help(state, &replies, Some(gate), &mut meta(), false).await;
    assert_eq!(outcome, Outcome::Success);
    let sent = sent(&replies);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].kind, "message");
    let help = Help::embedded().expect("embedded help");
    assert!(sent[0].body.contains(help.plaintext()));
    assert_eq!(counter(replies.metrics(), THROTTLED), throttled);
    assert_eq!(counter(replies.metrics(), USAGE), 1);
}

#[tokio::test]
async fn only_explicit_refusal_counts_as_throttling_and_only_reserve_errors_warn() {
    let state = TempState::open().await;
    let (logs, _guard) = Logs::capture();
    plaintext(&state, &Gate(false), 1).await;
    assert_eq!(logs.count(LIMIT_FAILED), 0);
    plaintext(&state, &Unavailable, 0).await;
    assert_eq!(logs.count(LIMIT_FAILED), 1);
    assert!(
        logs.field(LIMIT_FAILED, "error")
            .contains("reservation unavailable")
    );
    state.close().await;
}

#[derive(Default)]
struct Window {
    reserved: AtomicBool,
}

impl CardGate for Window {
    type Error = std::convert::Infallible;

    fn allow(&self, room: &str, user: &str) -> impl Future<Output = Result<bool, Self::Error>> {
        assert_eq!((room, user), ("505", "12345"));
        std::future::ready(Ok(!self.reserved.swap(true, Ordering::Relaxed)))
    }
}

async fn retry_after_interruption(state: &TempState, replies: &Replies<Transport>, gate: &Window) {
    assert!(gate.reserved.load(Ordering::Relaxed));
    assert_eq!(counter(replies.metrics(), THROTTLED), 0);
    assert_eq!(counter(replies.metrics(), USAGE), 0);
    plaintext(state, gate, 1).await;
}

#[tokio::test]
async fn failed_status_or_card_send_keeps_the_grant_on_retry() {
    let state = TempState::open().await;
    for failures in [&[true][..], &[false, true]] {
        let gate = Window::default();
        let replies = replies(Transport::failing(failures.iter().copied()));
        let outcome = deliver_help(&state, &replies, Some(&gate), &mut meta(), false).await;
        assert_eq!(outcome, Outcome::Permanent);
        let attempts = sent(&replies);
        assert_eq!(attempts.len(), failures.len());
        assert_eq!(attempts[0].kind, "message");
        if failures.len() == 2 {
            assert_eq!(attempts[1].kind, "image");
        }
        retry_after_interruption(&state, &replies, &gate).await;
    }
    state.close().await;
}

#[tokio::test]
async fn cancelling_the_in_flight_card_send_keeps_the_grant_on_retry() {
    let state = TempState::open().await;
    let gate = Window::default();
    let transport = Transport::default();
    let pause = transport.pause_send(2);
    let replies = replies(transport);
    let mut context = meta();
    let sending = deliver_help(&state, &replies, Some(&gate), &mut context, false);
    tokio::select! {
        outcome = sending => panic!("card send completed before cancellation: {outcome:?}"),
        () = async {
            while replies.sender().transport().script().sent.len() < 2 {
                tokio::task::yield_now().await;
            }
        } => {}
        () = tokio::time::sleep(Duration::from_secs(5)) => panic!("card send never started"),
    }
    assert!(pause.is_closed());
    assert_eq!(sent(&replies)[1].kind, "image");
    retry_after_interruption(&state, &replies, &gate).await;
    state.close().await;
}
