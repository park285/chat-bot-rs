use std::time::Duration;

use super::{AskTimeoutBudget, MAX_DURATION, validate_ask_timeout, validate_image_timeout};
use crate::errorchain::Chain;

const fn secs(value: u64) -> Duration {
    Duration::from_secs(value)
}

const fn millis(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn ask_budget_sums_stream_cleanup_and_grounding() {
    let budget = AskTimeoutBudget::new(secs(600), secs(15), Duration::ZERO).unwrap();
    assert_eq!(budget.minimum, secs(615));
    let grounded = AskTimeoutBudget::new(secs(600), secs(15), secs(30)).unwrap();
    assert_eq!(grounded.minimum, secs(645));
}

#[test]
fn ask_timeout_boundary_reports_every_term() {
    let error = validate_ask_timeout(millis(614_999), secs(600), secs(15), Duration::ZERO)
        .unwrap_err()
        .to_string();
    for fragment in [
        "command.ask_timeout_ms must be >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms;",
        "actual=614999",
        "required=615000",
        "AI_STREAM_TIMEOUT=600000",
        "command.cleanup_timeout_ms=15000",
    ] {
        assert!(error.contains(fragment), "{error:?} lacks {fragment:?}");
    }
    assert_eq!(
        validate_ask_timeout(secs(615), secs(600), secs(15), Duration::ZERO),
        Ok(())
    );
}

#[test]
fn ask_timeout_includes_grounding_budget() {
    let error = validate_ask_timeout(secs(644), secs(600), secs(15), secs(30))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("WEB_SEARCH_GROUNDING_TIMEOUT=30000"),
        "{error}"
    );
    assert_eq!(
        validate_ask_timeout(secs(645), secs(600), secs(15), secs(30)),
        Ok(())
    );
}

#[test]
fn ask_budget_rejects_missing_terms_and_overflow() {
    for (stream, cleanup, grounding) in [
        (Duration::ZERO, secs(1), Duration::ZERO),
        (secs(1), Duration::ZERO, Duration::ZERO),
        (MAX_DURATION, millis(1), Duration::ZERO),
        (secs(1), secs(1), MAX_DURATION),
    ] {
        assert!(AskTimeoutBudget::new(stream, cleanup, grounding).is_err());
    }
    let missing_cleanup =
        validate_ask_timeout(secs(615), secs(600), Duration::ZERO, Duration::ZERO).unwrap_err();
    assert!(
        Chain(&missing_cleanup)
            .to_string()
            .contains("command.cleanup_timeout_ms must be positive")
    );
    let missing_ask = validate_ask_timeout(Duration::ZERO, secs(600), secs(15), Duration::ZERO);
    assert!(
        missing_ask
            .unwrap_err()
            .to_string()
            .contains("command.ask_timeout_ms must be positive")
    );
}

#[test]
fn image_timeout_boundary_reports_every_term() {
    let error = validate_image_timeout(millis(134_999), secs(90))
        .unwrap_err()
        .to_string();
    for fragment in [
        "command.image_timeout_ms must be >= cumulative_image_download_budget + IMAGE_VISION_TIMEOUT + execution_margin;",
        "actual=134999",
        "required=135000",
        "cumulative_image_download_budget=30000",
        "IMAGE_VISION_TIMEOUT=90000",
        "execution_margin=15000",
    ] {
        assert!(error.contains(fragment), "{error:?} lacks {fragment:?}");
    }
    assert_eq!(validate_image_timeout(secs(135), secs(90)), Ok(()));
}

#[test]
fn image_timeout_reports_the_vision_term_before_the_configured_timeout() {
    for (image, vision, expected) in [
        (
            Duration::ZERO,
            Duration::ZERO,
            "calculate command image timeout budget: IMAGE_VISION_TIMEOUT must be positive: 0s",
        ),
        (
            Duration::ZERO,
            MAX_DURATION,
            "calculate command image timeout budget: command image timeout budget exceeds the maximum duration: download_budget=30000 IMAGE_VISION_TIMEOUT=9223372036855 execution_margin=15000",
        ),
        (
            Duration::ZERO,
            secs(90),
            "command.image_timeout_ms must be positive; actual=0",
        ),
    ] {
        let error = validate_image_timeout(image, vision).unwrap_err();
        assert_eq!(Chain(&error).to_string(), expected);
    }
}
