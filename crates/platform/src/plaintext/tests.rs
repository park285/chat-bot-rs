mod adversarial;
mod answers;
mod bidi;
mod composition;
mod fold;
mod literals;
mod name;
mod transport;

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::render_math_markdown;

pub(super) type Case = (&'static str, &'static str);

pub(super) const BOUND: Duration = Duration::from_secs(3);

pub(super) fn transported(input: &str) -> String {
    kakaoformat::render(&render_math_markdown(input))
}

pub(super) fn assert_renders(render: impl Fn(&str) -> String, cases: &[(&str, &str)]) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|&(input, want)| {
            let got = render(input);
            (got != want).then(|| format!("input={input:?} got={got:?} want={want:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

pub(super) fn assert_unchanged(render: impl Fn(&str) -> String, inputs: &[&str]) {
    let cases: Vec<(&str, &str)> = inputs.iter().map(|&input| (input, input)).collect();
    assert_renders(render, &cases);
}

pub(super) fn render_within(
    render: fn(&str) -> String,
    input: String,
    bound: Duration,
) -> Option<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(render(&input)));
    receiver.recv_timeout(bound).ok()
}
