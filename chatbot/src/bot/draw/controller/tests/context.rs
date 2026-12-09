use crate::bot::draw::controller::request::cut;

#[test]
fn context_cut_trims_whitespace_and_ascii() {
    assert_eq!(cut("  abc  ", 2), "ab");
    assert_eq!(cut("  abc  ", 3), "abc");
    assert_eq!(cut("", 500), "");
    assert_eq!(cut("\u{00a0} 정확히 \u{3000}", 500), "정확히");
}

#[test]
fn context_cut_truncates_hangul_and_emoji_by_scalar_count() {
    let hangul = "가".repeat(500);
    assert_eq!(cut(&hangul, 500), hangul);
    assert_eq!(cut(&format!("{hangul}끝"), 500), hangul);
    let spaced = format!("{} b", "a".repeat(499));
    assert_eq!(cut(&spaced, 500), "a".repeat(499));
    let emoji = format!("{}👩‍💻", "😀".repeat(499));
    assert_eq!(cut(&emoji, 500).chars().count(), 500);
    let repeated = "문장 ".repeat(800);
    assert!(cut(&repeated, 2000).chars().count() <= 2000);
}
