use std::time::Duration;

use uuid::{Uuid, Variant};

use super::observation::{Observation, Outcome, Provider, Usage, is_label, operation};

type Mutation = fn(&mut Observation);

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
