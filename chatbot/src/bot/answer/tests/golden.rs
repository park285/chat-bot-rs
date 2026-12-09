use crate::bot::answer::promise::promise_only;
use crate::bot::answer::video::fitted_fps;

#[test]
fn promise_only_caps_scan_at_64_kib_and_detects_short_promises() {
    assert!(promise_only("먼저 찾아보겠습니다."));
    assert!(!promise_only("오늘 서울 기온은 18도입니다."));
    let huge_promise = format!("{}먼저 찾아보겠습니다.", " ".repeat(65 * 1024));
    assert!(!promise_only(&huge_promise));
}

#[test]
fn fitted_fps_never_returns_nan_when_start_fps_equals_minimum() {
    let fps = fitted_fps(1_424_770, 77_803, 0.1, 1_648_585);
    assert!(fps.is_finite(), "{fps}");
    assert!((fps - 0.1).abs() < f64::EPSILON, "{fps}");
}
