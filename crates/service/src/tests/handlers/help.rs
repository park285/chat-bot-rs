use std::time::Duration;

use chatbot_features::questionhelp::Help;
use chatbot_inbox::Outcome;
use chatbot_state::testsupport::TempState;

use super::{deliver_help, exhausted};
use crate::tests::{Replies, Transport, counter, meta, replies, sent};
use crate::windows::Windows;

const THROTTLED: &str = "chat_bot_question_help_cards_throttled_total";
const USAGE: &str = "chat_bot_bot_usage_replies_total";

async fn plaintext(state: &TempState, windows: &Windows, throttled: u64) {
    let replies = replies(Transport::default());
    let outcome = deliver_help(state, &replies, Some(windows), &mut meta(), false).await;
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
async fn a_held_window_sends_plain_text_and_counts_as_throttling() {
    let state = TempState::open().await;
    plaintext(&state, &exhausted(), 1).await;
    state.close().await;
}

async fn retry_after_interruption(
    state: &TempState,
    replies: &Replies<Transport>,
    windows: &Windows,
) {
    assert_eq!(counter(replies.metrics(), THROTTLED), 0);
    assert_eq!(counter(replies.metrics(), USAGE), 0);
    plaintext(state, windows, 1).await;
}

#[tokio::test]
async fn failed_status_or_card_send_keeps_the_grant_on_retry() {
    let state = TempState::open().await;
    for failures in [&[true][..], &[false, true]] {
        let windows = Windows::default();
        let replies = replies(Transport::failing(failures.iter().copied()));
        let outcome = deliver_help(&state, &replies, Some(&windows), &mut meta(), false).await;
        assert_eq!(outcome, Outcome::Permanent);
        let attempts = sent(&replies);
        assert_eq!(attempts.len(), failures.len());
        assert_eq!(attempts[0].kind, "message");
        if failures.len() == 2 {
            assert_eq!(attempts[1].kind, "image");
        }
        retry_after_interruption(&state, &replies, &windows).await;
    }
    state.close().await;
}

#[tokio::test]
async fn cancelling_the_in_flight_card_send_keeps_the_grant_on_retry() {
    let state = TempState::open().await;
    let windows = Windows::default();
    let transport = Transport::default();
    let pause = transport.pause_send(2);
    let replies = replies(transport);
    let mut context = meta();
    let sending = deliver_help(&state, &replies, Some(&windows), &mut context, false);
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
    retry_after_interruption(&state, &replies, &windows).await;
    state.close().await;
}
