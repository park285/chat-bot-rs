use super::super::resolve_locale;

#[test]
fn resolves_script_priority() {
    assert_eq!(
        [
            "안녕하세요",
            "こんにちは",
            "你好世界",
            "hello world",
            "12345",
            "",
            "   ",
            "你好 こんにちは 안녕",
            "ｶﾀｶﾅ 你好",
            "\u{3005}",
            "\u{1100}",
        ]
        .map(resolve_locale),
        [
            "ko", "ja", "zh", "en", "en", "en", "en", "ko", "ja", "zh", "ko"
        ]
    );
}
