use std::time::{Duration, Instant};

use http::StatusCode;

use super::{End, MAX_SAMPLES, Measurement, Run, Tally};

fn measured(millis: u64) -> Measurement {
    Measurement {
        headers: Some((Duration::from_millis(1), StatusCode::OK)),
        elapsed: Duration::from_millis(millis),
        bytes: 10,
        end: End::Complete,
    }
}

#[test]
fn percentiles_use_the_floor_index_of_the_sorted_samples() {
    let mut tally = Tally::default();
    for millis in (1..=100).rev() {
        tally.record(measured(millis));
    }
    let [min, p50, p95, p99, max] = tally.completed.percentiles();
    assert_eq!(
        [min, p50, p95, p99, max].map(|value| value.as_millis()),
        [1, 50, 95, 99, 100]
    );
    assert!(tally.passed());
}

#[test]
fn failures_keep_the_first_error_and_fail_the_run() {
    let mut tally = Tally::default();
    tally.record(measured(4));
    tally.record(Measurement {
        headers: Some((Duration::from_millis(2), StatusCode::BAD_GATEWAY)),
        elapsed: Duration::from_millis(130),
        bytes: 3,
        end: End::Complete,
    });
    tally.record(Measurement {
        elapsed: Duration::from_millis(9),
        end: End::Failure("connect refused".to_owned()),
        ..Measurement::default()
    });
    let run = Run {
        transport: "h3",
        url: "https://127.0.0.1:3001/ready",
        duration: Duration::from_secs(5),
        concurrency: 2,
    };
    assert!(!tally.passed());
    assert_eq!(
        tally.summary(&run, Duration::from_secs(2)),
        vec![
            "transport=h3 url=https://127.0.0.1:3001/ready duration=5s concurrency=2 total=3 ok=1 fail=2 status_fail=1 rps=0.50 bytes=10 truncated=0 timeouts=0".to_owned(),
            "latency min=4ms p50=4ms p95=4ms p99=4ms max=4ms count=1".to_owned(),
            "header_latency min=1ms p50=1ms p95=1ms p99=1ms max=2ms count=2".to_owned(),
            "failure_latency min=9ms p50=9ms p95=9ms p99=9ms max=130ms count=2".to_owned(),
            "truncated_latency min=0s p50=0s p95=0s p99=0s max=0s count=0".to_owned(),
            "first_error=status 502".to_owned(),
        ]
    );
}

#[test]
fn an_empty_run_reports_zero_latencies() {
    let tally = Tally::default();
    assert!(!tally.passed());
    assert_eq!(tally.completed.percentiles(), [Duration::ZERO; 5]);
}

#[test]
fn samples_stay_bounded_under_a_long_run() {
    let started = Instant::now();
    let mut tally = Tally::default();
    let total = 3 * MAX_SAMPLES as u64;
    for index in 0..total {
        tally.record(measured(index % 1000 + 1));
    }
    let [min, p50, _, _, max] = tally.completed.percentiles();
    assert_eq!(tally.completed.nanos.len(), MAX_SAMPLES);
    assert_eq!(tally.ok, total);
    assert_eq!((min.as_millis(), max.as_millis()), (1, 1000));
    assert!((400..=600).contains(&p50.as_millis()), "p50 {p50:?}");
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn truncated_and_timed_out_bodies_are_not_completion_samples() {
    let mut tally = Tally::default();
    tally.record(Measurement {
        end: End::Truncated,
        ..measured(25)
    });
    tally.record(Measurement {
        end: End::Timeout(Duration::from_millis(50)),
        ..measured(50)
    });
    assert_eq!(
        (tally.ok, tally.headers.count, tally.completed.count),
        (1, 2, 0)
    );
    assert_eq!(
        (tally.truncated.count, tally.timeouts, tally.failed.count),
        (1, 1, 1)
    );
    assert_eq!(tally.truncated.max, Duration::from_millis(25));
    assert_eq!(tally.failed.min, Duration::from_millis(50));
    assert!(!tally.passed());
}
