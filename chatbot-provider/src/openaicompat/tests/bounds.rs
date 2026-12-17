use std::time::{Duration, Instant};

use chatbot_platform::sse::Event;

use crate::openaicompat::citations::strip_tracking_params;
use crate::openaicompat::meter::Receipt;
use crate::openaicompat::stream::Order;
use crate::openaicompat::text::TextStream;

const BUDGET: Duration = Duration::from_secs(30);

fn event(kind: &str, data: String) -> Event {
    Event {
        event_type: kind.as_bytes().to_vec(),
        data: data.into_bytes(),
    }
}

#[test]
fn many_small_deltas_stay_linear() {
    let mut receipt = Receipt::new("gpt-5.5");
    let mut stream = TextStream::new(&mut receipt);
    let mut order = Order::default();
    let delta = r#"{"type":"response.output_text.delta","delta":"xxxxxxxxxxxxxxxx"}"#;
    let started = Instant::now();
    for _ in 0..60_000 {
        order
            .dispatch(
                &event("response.output_text.delta", delta.to_owned()),
                &mut stream,
            )
            .expect("delta");
    }
    let completed =
        r#"{"type":"response.completed","response":{"status":"completed","output":[]}}"#;
    order
        .dispatch(
            &event("response.completed", completed.to_owned()),
            &mut stream,
        )
        .expect("completed");
    let result = stream.finish(order.terminal()).expect("result");
    assert_eq!(result.text.len(), 960_000);
    assert!(started.elapsed() < BUDGET, "{:?}", started.elapsed());
}

#[test]
fn largest_completed_event_parses_within_budget() {
    let item = r#"{"type":"message","status":"completed","content":[{"type":"output_text","text":"answer text","annotations":[{"type":"url_citation","title":"t","url":"https://example.com/a?utm_source=openai"}]}]}"#;
    let output = vec![item; 50_000].join(",");
    let payload = format!(
        r#"{{"type":"response.completed","response":{{"status":"completed","output":[{output}]}}}}"#
    );
    assert!(payload.len() > 9 << 20 && payload.len() < 10 << 20);
    let mut receipt = Receipt::new("gpt-5.5");
    let mut stream = TextStream::new(&mut receipt);
    let mut order = Order::default();
    let started = Instant::now();
    order
        .dispatch(&event("response.completed", payload), &mut stream)
        .expect("completed");
    let result = stream.finish(order.terminal()).expect("result");
    assert_eq!(result.text, "answer text");
    assert!(started.elapsed() < BUDGET, "{:?}", started.elapsed());
}

#[test]
fn tracking_parameter_strip_is_linear() {
    let text = "see https://example.com/a?utm_source=openai&k=v ".repeat(20_000);
    let started = Instant::now();
    let stripped = strip_tracking_params(&text);
    assert_eq!(stripped.matches("utm_source").count(), 0);
    let long_query = format!(
        "https://example.com/a?{}utm_source=openai",
        "k=v&".repeat(200_000)
    );
    assert!(!strip_tracking_params(&long_query).contains("utm_source"));
    assert!(started.elapsed() < BUDGET, "{:?}", started.elapsed());
}
