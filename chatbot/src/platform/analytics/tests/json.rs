use crate::platform::analytics::observation::{Billing, ImageUsage};
use crate::platform::analytics::snapshot::{
    Aggregate, Group, Metrics, Millis, Point, Snapshot, Window,
};

#[test]
fn billing_omits_only_absent_members_in_field_order() {
    let encode = |billing: &Billing| serde_json::to_string(billing).expect("encode billing");
    assert_eq!(encode(&Billing::default()), "{}");
    let full = Billing {
        service_tier: "priority".to_owned(),
        billable_search_requests: Some(0),
        image: Some(ImageUsage {
            text_input: 0,
            image_input: 2,
            image_output: None,
        }),
    };
    assert_eq!(
        encode(&full),
        r#"{"service_tier":"priority","billable_search_requests":0,"image":{"text_input":0,"image_input":2}}"#
    );
    let gemini = Billing {
        service_tier: "standard".to_owned(),
        billable_search_requests: None,
        image: Some(ImageUsage {
            text_input: 100,
            image_input: 0,
            image_output: Some(1680),
        }),
    };
    assert_eq!(
        encode(&gemini),
        r#"{"service_tier":"standard","image":{"text_input":100,"image_input":0,"image_output":1680}}"#
    );
}

#[test]
fn millisecond_metrics_print_integral_values_without_a_fraction() {
    let encode = |value: Option<Millis>| serde_json::to_string(&value).expect("encode millis");
    assert_eq!(encode(Some(Millis(250.0))), "250");
    assert_eq!(encode(Some(Millis(0.0))), "0");
    assert_eq!(encode(Some(Millis(83.29))), "83.29");
    assert_eq!(encode(Some(Millis(19.05))), "19.05");
    assert_eq!(encode(Some(Millis(86_400_000.0))), "86400000");
    assert_eq!(encode(None), "null");
}

#[test]
fn snapshot_members_keep_the_wire_order() {
    let metrics = Metrics {
        count: 1,
        succeeded: 1,
        average_ms: Some(Millis(2.5)),
        p95_ms: Some(Millis(3.0)),
        estimated_cost_usd: Some("0.5".to_owned()),
        ..Metrics::default()
    };
    let snapshot = Snapshot {
        status: "ok",
        window: Window::Week,
        from: 1,
        to: 2,
        bucket_seconds: 3600,
        generated_at: 2,
        available_since: None,
        coverage: "recorded_calls",
        recording_errors: 4,
        aggregate: Aggregate {
            calls: metrics.clone(),
            requests: Metrics::default(),
            series: vec![Point {
                at: 0,
                metrics: metrics.clone(),
            }],
            request_series: Vec::new(),
            groups: vec![Group {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                operation: "o".to_owned(),
                metrics,
            }],
        },
    };
    let metrics_json = r#"{"count":1,"succeeded":1,"failed":0,"canceled":0,"unknown":0,"averageMs":2.5,"p95Ms":3,"inputTokens":0,"outputTokens":0,"cachedInputTokens":0,"cacheWriteTokens":0,"reasoningOutputTokens":0,"usageReported":0,"estimatedCostUsd":"0.5","costComplete":0,"searchRequests":0}"#;
    let empty_json = r#"{"count":0,"succeeded":0,"failed":0,"canceled":0,"unknown":0,"averageMs":null,"p95Ms":null,"inputTokens":0,"outputTokens":0,"cachedInputTokens":0,"cacheWriteTokens":0,"reasoningOutputTokens":0,"usageReported":0,"estimatedCostUsd":null,"costComplete":0,"searchRequests":0}"#;
    let want = format!(
        r#"{{"status":"ok","window":"7d","from":1,"to":2,"bucketSeconds":3600,"generatedAt":2,"availableSince":null,"coverage":"recorded_calls","recordingErrors":4,"calls":{metrics_json},"requests":{empty_json},"series":[{{"at":0,"metrics":{metrics_json}}}],"requestSeries":[],"groups":[{{"provider":"p","model":"m","operation":"o","metrics":{metrics_json}}}]}}"#
    );
    assert_eq!(
        serde_json::to_string(&snapshot).expect("encode snapshot"),
        want
    );
}
