use crate::answer::video::fitted_fps;

#[test]
fn fitted_fps_never_returns_nan_when_start_fps_equals_minimum() {
    let fps = fitted_fps(1_424_770, 77_803, 0.1, 1_648_585);
    assert!(fps.is_finite(), "{fps}");
    assert!((fps - 0.1).abs() < f64::EPSILON, "{fps}");
}
