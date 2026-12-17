use crate::plaintext::{fold_eq_ascii, lossy_string, lower};

#[test]
fn lower_uses_simple_case_mapping() {
    assert_eq!(lower("\u{130}STANBUL \u{212a}"), "istanbul k");
    assert_eq!(lower("ǅ ΣΑΣ"), "ǆ σασ");
}

#[test]
fn ascii_folding_accepts_kelvin_and_long_s() {
    assert!(fold_eq_ascii("\u{212a}B", "kb"));
    assert!(fold_eq_ascii("\u{17f}VG", "svg"));
    assert!(!fold_eq_ascii("svgz", "svg"));
}

#[test]
fn invalid_bytes_become_one_replacement_each() {
    assert_eq!(lossy_string(b"a\xff\xfeb"), "a\u{fffd}\u{fffd}b");
}
