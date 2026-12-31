use time::Month;

use super::{ARGON, GLOBAL, LUNA, Mutation, SOL, TERRA, day, observation, reported};
use crate::pricing::{self, Estimate};
use chatbot_observability::analytics::{Billing, ImageUsage, Observation, Provider, Usage};

const SECOND_MS: i64 = 1000;
const SUBSET_USAGE: Usage = Usage {
    reported: true,
    input: 1000,
    output: 100,
    cached_input: 200,
    cache_write: 0,
    reasoning_output: 70,
};

fn priced(nanodollars: i64, complete: bool, version: &str) -> Estimate {
    Estimate {
        nanodollars: Some(nanodollars),
        complete,
        version: version.to_owned(),
    }
}

fn unpriced(version: &str) -> Estimate {
    Estimate {
        nanodollars: None,
        complete: false,
        version: version.to_owned(),
    }
}

fn estimate(mut observation: Observation, usage: Usage) -> Estimate {
    observation.usage = usage;
    pricing::estimate(&observation)
}

#[test]
fn vertex_flash_prices_cache_and_reasoning_subsets_by_date() {
    let flash = |started_ms| {
        estimate(
            observation(Provider::Vertex, "gemini-3.8-flash", GLOBAL, started_ms),
            SUBSET_USAGE,
        )
    };
    assert_eq!(
        flash(day(2026, Month::September, 14)),
        priced(990_000, true, "vertex-global-2026-09-13")
    );
    assert_eq!(
        flash(day(2027, Month::January, 1)),
        priced(1_980_000, true, "vertex-global-2027-01-01")
    );
}

#[test]
fn argon_standard_tokens_follow_provider_and_date() {
    let december = day(2026, Month::December, 1);
    for (provider, region, started_ms, want) in [
        (
            Provider::GeminiApi,
            "",
            december - SECOND_MS,
            priced(2_620_000, true, "gemini-standard-2026-10-20"),
        ),
        (
            Provider::GeminiApi,
            "",
            december,
            priced(5_240_000, true, "gemini-standard-2026-12-01"),
        ),
        (
            Provider::Vertex,
            GLOBAL,
            december,
            priced(5_240_000, true, "gemini-standard-2026-12-01"),
        ),
        (
            Provider::GeminiApi,
            "",
            day(2026, Month::October, 19),
            unpriced("unpriced"),
        ),
        (
            Provider::Vertex,
            "us-central1",
            day(2026, Month::October, 21),
            unpriced("unpriced"),
        ),
    ] {
        assert_eq!(
            estimate(
                observation(provider, ARGON, region, started_ms),
                SUBSET_USAGE
            ),
            want
        );
    }
}

#[test]
fn gemini4_service_tier_scales_rates_or_stays_unpriced() {
    let november = day(2026, Month::November, 26);
    let december = day(2026, Month::December, 1);
    for (model, tier, started_ms, want) in [
        (
            ARGON,
            "standard",
            november,
            priced(2_620_000, true, "gemini-standard-2026-10-20"),
        ),
        (
            ARGON,
            "priority",
            november,
            priced(4_716_000, true, "gemini-standard-2026-10-20-priority"),
        ),
        (
            ARGON,
            "priority",
            december,
            priced(9_432_000, true, "gemini-standard-2026-12-01-priority"),
        ),
        (
            "gemini-4-neon",
            "priority",
            november,
            priced(7_074_000, true, "gemini-standard-2026-11-18-priority"),
        ),
        (ARGON, "flex", november, unpriced("unpriced-tier")),
        (ARGON, "provisioned", november, unpriced("unpriced-tier")),
        (
            ARGON,
            "on_demand_future",
            november,
            unpriced("unpriced-tier"),
        ),
    ] {
        let mut observation = observation(Provider::Vertex, model, GLOBAL, started_ms);
        observation.usage = SUBSET_USAGE;
        observation.billing.service_tier = tier.to_owned();
        assert_eq!(pricing::estimate(&observation), want, "{model} {tier}");
    }
}

fn gemini_api(model: &str, started_ms: i64) -> Estimate {
    estimate(
        observation(Provider::GeminiApi, model, "", started_ms),
        SUBSET_USAGE,
    )
}

#[test]
fn neon_follows_its_effective_date() {
    let neon = priced(3_930_000, true, "gemini-standard-2026-11-18");
    let launch = day(2026, Month::November, 18);
    let december = day(2026, Month::December, 1);
    assert_eq!(gemini_api("gemini-4-neon", launch), neon);
    assert_eq!(gemini_api("gemini-4-neon", december), neon);
    assert_eq!(
        gemini_api("gemini-4-neon", launch - SECOND_MS),
        unpriced("unpriced")
    );
    let vertex = |region, started_ms| {
        estimate(
            observation(Provider::Vertex, "gemini-4-neon", region, started_ms),
            SUBSET_USAGE,
        )
    };
    assert_eq!(vertex(GLOBAL, december), neon);
    assert_eq!(
        vertex("us-central1", launch + super::DAY_MS),
        unpriced("unpriced")
    );
}

#[test]
fn carbon_prices_only_the_gemini_api() {
    let launch = day(2026, Month::November, 10);
    let december = day(2026, Month::December, 1);
    assert_eq!(
        gemini_api("gemini-4-carbon", launch),
        priced(2_620_000, true, "gemini-standard-2026-11-10")
    );
    assert_eq!(
        gemini_api("gemini-4-carbon", december),
        priced(5_240_000, true, "gemini-standard-2026-12-01")
    );
    assert_eq!(
        gemini_api("gemini-4-carbon", launch - SECOND_MS),
        unpriced("unpriced")
    );
    let vertex = observation(
        Provider::Vertex,
        "gemini-4-carbon",
        GLOBAL,
        launch + super::DAY_MS,
    );
    assert_eq!(estimate(vertex, SUBSET_USAGE), unpriced("unpriced"));
}

#[test]
fn missing_or_additional_costs_are_not_invented() {
    let started_ms = day(2026, Month::September, 14);
    let base = || {
        let mut observation = observation(Provider::Vertex, "gemini-3.8-flash", GLOBAL, started_ms);
        observation.usage = reported(100, 0, 0);
        observation
    };
    let mutations: [Mutation; 4] = [
        |o| o.model = "unpriced-model".to_owned(),
        |o| o.usage.reported = false,
        |o| o.usage.cached_input = 101,
        |o| o.usage.input = i64::MAX,
    ];
    for mutate in mutations {
        let mut observation = base();
        mutate(&mut observation);
        let estimate = pricing::estimate(&observation);
        assert_eq!((estimate.nanodollars, estimate.complete), (None, false));
    }
    let mut searched = base();
    searched.search_requests = 1;
    let estimate = pricing::estimate(&searched);
    assert!(estimate.nanodollars.is_some());
    assert!(!estimate.complete);
}

#[test]
fn openai_standard_tokens_price_subsets_and_long_context() {
    let started_ms = day(2026, Month::September, 30);
    for (model, input, cached, output, want, version) in [
        (LUNA, 1000, 200, 100, 132_000, "openai-standard-2026-09-22"),
        (SOL, 1000, 200, 100, 2_620_000, "openai-standard-2026-09-30"),
        (
            LUNA,
            272_000,
            200,
            100,
            27_232_000,
            "openai-standard-2026-09-22",
        ),
        (
            LUNA,
            272_001,
            200,
            100,
            54_439_200,
            "openai-standard-2026-09-22",
        ),
        (
            SOL,
            272_001,
            200,
            100,
            1_088_744_000,
            "openai-standard-2026-09-30",
        ),
        (SOL, 1000, 1000, 0, 100_000, "openai-standard-2026-09-30"),
        (SOL, 0, 0, 0, 0, "openai-standard-2026-09-30"),
    ] {
        let mut usage = reported(input, cached, output);
        usage.reasoning_output = output;
        assert_eq!(
            estimate(observation(Provider::OpenAi, model, "", started_ms), usage),
            priced(want, true, version),
            "{model} {input}"
        );
    }
}

#[test]
fn openai_unknown_costs_stay_unknown() {
    let started_ms = day(2026, Month::September, 30);
    let base = || {
        let mut observation = observation(Provider::OpenAi, SOL, "", started_ms);
        observation.usage = reported(1000, 0, 0);
        observation
    };
    let mutations: [Mutation; 7] = [
        |o| o.model = "gpt-6.1-sol-unknown".to_owned(),
        |o| o.region = "eu".to_owned(),
        |o| o.started_at -= std::time::Duration::from_secs(1),
        |o| o.usage.reported = false,
        |o| o.usage.cache_write = 1001,
        |o| o.usage.cached_input = 1001,
        |o| o.usage.input = i64::MAX,
    ];
    for mutate in mutations {
        let mut observation = base();
        mutate(&mut observation);
        let estimate = pricing::estimate(&observation);
        assert_eq!((estimate.nanodollars, estimate.complete), (None, false));
    }
    for search_requests in [0, 2] {
        let mut observation = base();
        observation.additional_cost_unknown = true;
        observation.search_requests = search_requests;
        let estimate = pricing::estimate(&observation);
        assert_eq!(
            (estimate.nanodollars, estimate.complete),
            (Some(2_000_000), false)
        );
    }
}

#[test]
fn openai_cache_writes_use_write_rates() {
    for (model, input, cached, write, output, want) in [
        (LUNA, 1000, 200, 300, 100, 139_500),
        (SOL, 1000, 200, 300, 100, 2_770_000),
        (TERRA, 1000, 200, 300, 100, 2_990_000),
        (LUNA, 272_001, 200, 300, 100, 54_454_200),
        (SOL, 272_001, 200, 300, 100, 1_089_044_000),
        (SOL, 1000, 0, 1000, 0, 2_500_000),
        (LUNA, 75_897, 0, 6166, 8277, 11_882_350),
    ] {
        let usage = Usage {
            cache_write: write,
            reasoning_output: output,
            ..reported(input, cached, output)
        };
        let started_ms = day(2026, Month::September, 30);
        let estimate = estimate(observation(Provider::OpenAi, model, "", started_ms), usage);
        assert_eq!(
            (estimate.nanodollars, estimate.complete),
            (Some(want), true),
            "{model} {input}"
        );
    }
}

#[test]
fn openai_billable_searches_and_actual_tier_are_priced() {
    for (tier, billable, unknown, want, complete) in [
        ("default", Some(2), false, 22_770_000, true),
        ("default", Some(0), false, 2_770_000, true),
        ("priority", Some(2), false, 25_540_000, true),
        ("flex", Some(2), false, 21_385_000, true),
        ("", None, false, 2_770_000, false),
        ("default", Some(2), true, 22_770_000, false),
    ] {
        let mut observation =
            observation(Provider::OpenAi, SOL, "", day(2026, Month::September, 30));
        observation.usage = Usage {
            cache_write: 300,
            ..reported(1000, 200, 100)
        };
        observation.search_requests = 4;
        observation.billing = Billing {
            service_tier: tier.to_owned(),
            billable_search_requests: billable,
            image: None,
        };
        observation.additional_cost_unknown = unknown;
        let estimate = pricing::estimate(&observation);
        assert_eq!(
            (estimate.nanodollars, estimate.complete),
            (Some(want), complete),
            "{tier}"
        );
    }
}

#[test]
fn direct_image_cost_separates_text_and_image_input() {
    let mut observation = observation(
        Provider::OpenAi,
        "gpt-image-2",
        "",
        day(2026, Month::September, 30),
    );
    observation.operation = "image_edit".to_owned();
    observation.usage = reported(300, 0, 400);
    observation.billing.image = Some(ImageUsage {
        text_input: 100,
        image_input: 200,
        image_output: None,
    });
    assert_eq!(
        pricing::estimate(&observation),
        priced(14_100_000, true, "openai-images-2026-09-30")
    );
    observation.billing.image = Some(ImageUsage {
        text_input: 101,
        image_input: 200,
        image_output: None,
    });
    assert_eq!(pricing::estimate(&observation), unpriced("unpriced-image"));
}

#[test]
fn nano_banana_3_cost_separates_text_and_image_output() {
    let mut observation = observation(
        Provider::GeminiApi,
        "gemini-nano-banana-3",
        "",
        day(2026, Month::December, 8),
    );
    observation.operation = "image_generation".to_owned();
    observation.usage = Usage {
        reported: true,
        input: 1000,
        output: 2080,
        cached_input: 0,
        cache_write: 0,
        reasoning_output: 300,
    };
    observation.billing.image = Some(ImageUsage {
        text_input: 1000,
        image_input: 0,
        image_output: Some(1680),
    });
    assert_eq!(
        pricing::estimate(&observation),
        priced(54_900_000, true, "gemini-images-2026-12-08")
    );
    observation.search_requests = 2;
    assert_eq!(
        pricing::estimate(&observation),
        priced(54_900_000, false, "gemini-images-2026-12-08")
    );
    let mut vertex = observation;
    vertex.provider = Provider::Vertex;
    vertex.region = "global".to_owned();
    vertex.search_requests = 0;
    assert_eq!(
        pricing::estimate(&vertex),
        priced(54_900_000, true, "gemini-images-2026-12-08")
    );
    vertex.billing.service_tier = "priority".to_owned();
    assert_eq!(pricing::estimate(&vertex), unpriced("unpriced-image-tier"));
}

#[test]
fn nano_banana_3_prices_zero_image_output_and_rejects_invalid_cases() {
    let launch = day(2026, Month::December, 8);
    let mut refused = observation(Provider::GeminiApi, "gemini-nano-banana-3", "", launch);
    refused.usage = Usage {
        reported: true,
        input: 100,
        output: 40,
        cached_input: 0,
        cache_write: 0,
        reasoning_output: 40,
    };
    refused.billing.image = Some(ImageUsage {
        text_input: 100,
        image_input: 0,
        image_output: Some(0),
    });
    assert_eq!(
        pricing::estimate(&refused),
        priced(450_000, true, "gemini-images-2026-12-08")
    );

    let mut pre_launch = observation(
        Provider::GeminiApi,
        "gemini-nano-banana-3",
        "",
        launch - SECOND_MS,
    );
    pre_launch.usage = refused.usage;
    pre_launch.billing = refused.billing.clone();
    assert_eq!(pricing::estimate(&pre_launch), unpriced("unpriced-image"));

    let mut cached = refused.clone();
    cached.usage.cached_input = 10;
    assert_eq!(pricing::estimate(&cached), unpriced("unpriced-image"));

    let mut over_output = refused.clone();
    over_output.billing.image = Some(ImageUsage {
        text_input: 100,
        image_input: 0,
        image_output: Some(41),
    });
    assert_eq!(pricing::estimate(&over_output), unpriced("unpriced-image"));

    refused.billing.image = Some(ImageUsage {
        text_input: 100,
        image_input: 0,
        image_output: None,
    });
    assert_eq!(pricing::estimate(&refused), unpriced("unpriced-image"));
}
