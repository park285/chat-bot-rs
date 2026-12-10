use std::time::Duration;

use time::Month;
use uuid::{Uuid, Variant};

use super::{LUNA, Mutation, SOL, day};
use crate::platform::analytics::observation::{
    Observation, Outcome, Provider, Usage, is_label, operation,
};
use crate::platform::analytics::pricing::{TokenPrice, latest_price};
use crate::platform::analytics::snapshot::Window;
use crate::storage::statedb::from_unix_ms;

#[test]
fn provider_and_operation_pairs_follow_the_closed_set() {
    for (provider, operation, want) in [
        (Provider::OpenAi, "generation", true),
        (Provider::Vertex, "generation", true),
        (Provider::GeminiApi, "generation", true),
        (Provider::Anthropic, "generation", true),
        (Provider::AnthropicCompatible, "grounding", true),
        (Provider::Chatbot, "request", true),
        (Provider::Chatbot, "generation", false),
        (Provider::OpenAi, "request", false),
    ] {
        let mut observation = Observation::start(provider, "model", "", operation);
        observation.outcome = Some(Outcome::Succeeded);
        assert_eq!(observation.is_valid(), want, "{provider:?} {operation}");
    }
}

#[test]
fn validation_rejects_broken_usage_labels_and_bounds() {
    let base = || {
        let mut observation = Observation::start(Provider::OpenAi, "model", "", "generation");
        observation.outcome = Some(Outcome::Succeeded);
        observation
    };
    let mutations: [Mutation; 9] = [
        |o| o.outcome = None,
        |o| o.duration = Duration::from_hours(24) + Duration::from_nanos(1),
        |o| o.search_requests = -1,
        |o| o.usage.cached_input = 1,
        |o| o.usage.reasoning_output = 1,
        |o| o.model = "model name".to_owned(),
        |o| o.billing.billable_search_requests = Some(1),
        |o| o.billing.service_tier = "tier/x".to_owned(),
        |o| o.usage.cache_write = -1,
    ];
    for mutate in mutations {
        let mut observation = base();
        mutate(&mut observation);
        assert!(!observation.is_valid(), "{observation:?}");
    }
    let mut longest = base();
    longest.duration = Duration::from_hours(24);
    assert!(longest.is_valid());
}

#[test]
fn labels_are_bounded_ascii_identifiers() {
    assert!(is_label("gpt-6.1_sol"));
    assert!(is_label(&"a".repeat(128)));
    for rejected in ["", "a b", "모델", "a/b", &"a".repeat(129)] {
        assert!(!is_label(rejected), "{rejected}");
    }
    assert_eq!(
        operation(Some("context_memory"), "generation"),
        "context_memory"
    );
    assert_eq!(operation(Some("bad label"), "generation"), "generation");
    assert_eq!(operation(None, "generation"), "generation");
}

#[test]
fn started_observations_carry_random_v4_ids_until_finished() {
    let started = Observation::start(Provider::Chatbot, "webhook", "", "request");
    let id = Uuid::parse_str(&started.id).expect("canonical id");
    assert_eq!(started.id, id.hyphenated().to_string());
    assert_eq!(
        (id.get_version_num(), id.get_variant()),
        (4, Variant::RFC4122)
    );
    assert_ne!(
        started.id,
        Observation::start(Provider::Chatbot, "webhook", "", "request").id
    );
    assert_eq!(started.outcome, None);
    let usage = Usage {
        reported: true,
        ..Usage::default()
    };
    let finished = started.finish(usage, Outcome::Canceled);
    assert_eq!(
        (finished.outcome, finished.usage),
        (Some(Outcome::Canceled), usage)
    );
    assert!(finished.is_valid());
}

#[test]
fn windows_bound_their_series() {
    for (value, window) in [
        ("24h", Window::Day),
        ("7d", Window::Week),
        ("30d", Window::Month),
    ] {
        assert_eq!(value.parse::<Window>(), Ok(window));
        assert_eq!(window.as_str(), value);
        assert!(window.span_ms() / window.bucket_ms() <= 288);
    }
    let rejected = "all".parse::<Window>().expect_err("unbounded window");
    assert_eq!(rejected.to_string(), "window must be 24h, 7d, or 30d");
}

#[test]
fn latest_price_uses_the_effective_window_regardless_of_order() {
    let first = day(2026, Month::September, 1);
    let next = first + super::DAY_MS;
    let price = |model, since_ms, version| TokenPrice {
        model,
        since_ms,
        input: 0,
        cached_input: 0,
        cache_write: 0,
        output: 0,
        long_context_above: 0,
        version,
    };
    let prices = [
        price(LUNA, next, "new"),
        price(SOL, next, "other"),
        price(LUNA, first, "old"),
    ];
    let at = |ms: i64, nanos: i64| {
        let base = from_unix_ms(ms);
        let shift = Duration::from_nanos(nanos.unsigned_abs());
        if nanos < 0 {
            base - shift
        } else {
            base + shift
        }
    };
    for (started_at, want) in [
        (at(first, -1), None),
        (at(first, 0), Some("old")),
        (at(next, -1), Some("old")),
        (at(next, 0), Some("new")),
        (at(next + super::HOUR_MS, 0), Some("new")),
    ] {
        let version = latest_price(&prices, LUNA, started_at).map(|price| price.version);
        assert_eq!(version, want);
    }
    assert_eq!(latest_price(&prices, "unknown", at(next, 0)), None);
}

#[test]
fn price_dates_are_utc_midnights() {
    assert_eq!(day(2026, Month::October, 1), 1_790_812_800_000);
    assert_eq!(day(2027, Month::January, 1), 1_798_761_600_000);
}
