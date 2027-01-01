use time::Month;

use super::estimate::{Estimate, OVERFLOW, priced_sum, utc_midnight_ms};
use chatbot_observability::analytics::{ImageUsage, Observation, Provider};
use chatbot_platform::sqlite::from_unix_ms;

const UNPRICED_IMAGE: &str = "unpriced-image";
const UNPRICED_IMAGE_TIER: &str = "unpriced-image-tier";
const IMAGE_PRICES_SINCE_MS: i64 = utc_midnight_ms(2026, Month::September, 30);
const IMAGE_VERSION: &str = "openai-images-2026-09-30";
const TEXT_INPUT_RATE: i64 = 5000;
const IMAGE_INPUT_RATE: i64 = 8000;
const OUTPUT_RATE: i64 = 30_000;
const IMAGE_MODELS: [&str; 5] = [
    "gpt-image-2",
    "gpt-image-2.5-flare",
    "gpt-image-2.5-sunburst",
    "gpt-image-2.5-flare-2026-09-08",
    "gpt-image-2.5-sunburst-2026-09-08",
];
const NANO_BANANA_3_MODEL: &str = "gemini-nano-banana-3";
const NANO_BANANA_3_SINCE_MS: i64 = utc_midnight_ms(2026, Month::December, 8);
const NANO_BANANA_3_VERSION: &str = "gemini-images-2026-12-08";
const NANO_BANANA_3_INPUT_RATE: i64 = 1500;
const NANO_BANANA_3_TEXT_OUTPUT_RATE: i64 = 7500;
const NANO_BANANA_3_IMAGE_OUTPUT_RATE: i64 = 30_000;

pub fn estimate(observation: &Observation, image: ImageUsage) -> Estimate {
    match observation.provider {
        Provider::OpenAi => estimate_openai(observation, image),
        Provider::GeminiApi | Provider::Vertex => estimate_gemini(observation, image),
        _ => Estimate::unpriced(UNPRICED_IMAGE),
    }
}

fn estimate_openai(observation: &Observation, image: ImageUsage) -> Estimate {
    if !observation.region.is_empty()
        || observation.started_at < from_unix_ms(IMAGE_PRICES_SINCE_MS)
        || !IMAGE_MODELS.contains(&observation.model.as_str())
        || image.image_output.is_some()
    {
        return Estimate::unpriced(UNPRICED_IMAGE);
    }
    if !matches!(
        observation.billing.service_tier.as_str(),
        "" | "default" | "standard"
    ) {
        return Estimate::unpriced(UNPRICED_IMAGE_TIER);
    }
    let usage = observation.usage;
    if image.image_input > usage.input
        || image.text_input != usage.input - image.image_input
        || usage.cached_input != 0
        || usage.cache_write != 0
    {
        return Estimate::unpriced(UNPRICED_IMAGE);
    }
    priced_sum(&[
        (image.text_input, TEXT_INPUT_RATE),
        (image.image_input, IMAGE_INPUT_RATE),
        (usage.output, OUTPUT_RATE),
    ])
    .map_or_else(
        || Estimate::unpriced(OVERFLOW),
        |cost| Estimate {
            nanodollars: Some(cost),
            complete: !observation.additional_cost_unknown,
            version: IMAGE_VERSION.to_owned(),
        },
    )
}

fn estimate_gemini(observation: &Observation, image: ImageUsage) -> Estimate {
    let region_ok = match observation.provider {
        Provider::GeminiApi => observation.region.is_empty(),
        Provider::Vertex => observation.region == "global",
        _ => false,
    };
    if !region_ok
        || observation.started_at < from_unix_ms(NANO_BANANA_3_SINCE_MS)
        || observation.model != NANO_BANANA_3_MODEL
    {
        return Estimate::unpriced(UNPRICED_IMAGE);
    }
    if !matches!(observation.billing.service_tier.as_str(), "" | "standard") {
        return Estimate::unpriced(UNPRICED_IMAGE_TIER);
    }
    let Some(image_output) = image.image_output else {
        return Estimate::unpriced(UNPRICED_IMAGE);
    };
    let usage = observation.usage;
    if image_output > usage.output || usage.cached_input != 0 || usage.cache_write != 0 {
        return Estimate::unpriced(UNPRICED_IMAGE);
    }
    let text_and_thinking_output = usage.output - image_output;
    priced_sum(&[
        (usage.input, NANO_BANANA_3_INPUT_RATE),
        (text_and_thinking_output, NANO_BANANA_3_TEXT_OUTPUT_RATE),
        (image_output, NANO_BANANA_3_IMAGE_OUTPUT_RATE),
    ])
    .map_or_else(
        || Estimate::unpriced(OVERFLOW),
        |cost| Estimate {
            nanodollars: Some(cost),
            complete: observation.search_requests == 0 && !observation.additional_cost_unknown,
            version: NANO_BANANA_3_VERSION.to_owned(),
        },
    )
}
