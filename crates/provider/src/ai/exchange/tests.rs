use std::assert_matches;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::analytics::{Observation, Outcome, Provider};
use tokio::time::Instant;

use super::fixture::{Recorded, Reply, Stub, http};
use super::{
    BodyError, EventStream, Meter, SharedRecorder, StreamError, StreamLimits, read_error_body,
    read_limited, status_error, strict_json,
};
use crate::ai::attempt::Abandonment;

async fn response(reply: Reply) -> (Stub, reqwest::Response) {
    let stub = Stub::start(vec![reply]).await;
    let response = http().get(&stub.url).send().await.expect("send");
    (stub, response)
}

fn limits(total_bytes: usize, event_bytes: usize) -> StreamLimits {
    StreamLimits {
        total_bytes,
        event_bytes: NonZeroUsize::new(event_bytes).expect("non-zero"),
    }
}

async fn drain(stream: &mut EventStream) -> (Vec<Vec<u8>>, Option<StreamError>) {
    let mut data = Vec::new();
    loop {
        match stream.next().await {
            Ok(Some(event)) => data.push(event.data),
            Ok(None) => return (data, None),
            Err(error) => return (data, Some(error)),
        }
    }
}

#[tokio::test]
async fn event_stream_delivers_complete_events_before_the_total_limit() {
    let body = "data: a\n\ndata: b\n\ndata: c\n\n";
    let (_stub, reply) = response(Reply::events(body)).await;
    let mut stream = EventStream::new(reply, limits(18, 64));
    let (data, error) = drain(&mut stream).await;
    assert_eq!(data, [b"a".to_vec(), b"b".to_vec()]);
    assert_matches!(error, Some(StreamError::TooLarge), "{error:?}");
}

#[tokio::test]
async fn event_stream_accepts_a_body_that_ends_exactly_at_the_limit() {
    let body = "data: a\n\ndata: b\n\n";
    let (_stub, reply) = response(Reply::events(body)).await;
    let mut stream = EventStream::new(reply, limits(body.len(), 64));
    let (data, error) = drain(&mut stream).await;
    assert_eq!(data, [b"a".to_vec(), b"b".to_vec()]);
    assert!(error.is_none(), "{error:?}");
}

#[tokio::test]
async fn event_stream_reports_oversized_frames() {
    let body = format!("data: {}\n\n", "x".repeat(100));
    let (_stub, reply) = response(Reply::events(body)).await;
    let mut stream = EventStream::new(reply, limits(4096, 32));
    let (data, error) = drain(&mut stream).await;
    assert_eq!(data, Vec::<Vec<u8>>::new());
    assert_matches!(error, Some(StreamError::Frame(_)), "{error:?}");
}

#[tokio::test]
async fn read_limited_accepts_the_limit_and_rejects_one_more_byte() {
    let (_stub, mut exact) = response(Reply::json(200, "1234")).await;
    assert_eq!(
        read_limited(&mut exact, 4, None).await.expect("exact"),
        b"1234"
    );
    let (_stub, mut over) = response(Reply::json(200, "12345")).await;
    assert_matches!(
        read_limited(&mut over, 4, None).await,
        Err(BodyError::TooLarge)
    );
}

#[tokio::test]
async fn read_error_body_gives_up_on_a_stalled_body_after_five_seconds() {
    let (_stub, mut stalled) = response(Reply::stall_after("partial")).await;
    tokio::time::pause();
    let started = Instant::now();
    assert_eq!(read_error_body(&mut stalled, 64).await, None);
    let elapsed = started.elapsed();
    assert!(
        (Duration::from_secs(5)..Duration::from_secs(6)).contains(&elapsed),
        "{elapsed:?}"
    );
}

#[tokio::test]
async fn status_error_carries_retry_after() {
    let (_stub, reply) = response(Reply::json(503, "{}").header("Retry-After", "7")).await;
    let error = status_error("probe op", &reply);
    assert_eq!(error.status, 503);
    assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
    assert_eq!(error.to_string(), "probe op status 503");
}

#[test]
fn meter_records_once_and_marks_dropped_attempts_canceled() {
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let start = || Observation::start(Provider::Anthropic, "m", "", "op");
    Meter::start(Some(&sink), start(), Abandonment::default()).finish(Outcome::Failed);
    drop(Meter::start(Some(&sink), start(), Abandonment::default()));
    Meter::start(None, start(), Abandonment::default()).finish(Outcome::Succeeded);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Canceled]);
}

#[test]
fn strict_json_rejects_duplicates_arrays_and_trailing_data() {
    #[derive(serde::Deserialize, Debug)]
    struct Probe {
        #[serde(default)]
        value: Option<i64>,
    }
    assert_eq!(
        strict_json::<Probe>(br#"{"value":1}"#)
            .expect("object")
            .and_then(|probe| probe.value),
        Some(1)
    );
    assert!(strict_json::<Probe>(b" null ").expect("null").is_none());
    for raw in [
        br#"{"value":1,"value":2}"#.as_slice(),
        br#"{"other":1,"other":2}"#,
        b"[1]",
        b"{} {}",
        b"\"text\"",
    ] {
        assert!(strict_json::<Probe>(raw).is_err(), "{raw:?}");
    }
}
