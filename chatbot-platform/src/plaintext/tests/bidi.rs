use regex::Regex;

use crate::plaintext::strip_bidi_controls;

const OTHER_UNICODE: &str = "한국어 العربية עברית 👩\u{200d}💻 A\u{200b}B\u{2060}C\u{feff}D";

const INTERLEAVED_CONTROLS: &str = "가\u{61c}나\u{200e}다\u{200f}라\u{202a}마\u{202b}바\u{202c}사\u{202d}아\u{202e}자\u{2066}차\u{2067}카\u{2068}타\u{2069}파";

#[test]
fn removes_every_bidi_control_scalar() {
    let bidi = Regex::new(r"\p{Bidi_Control}").expect("Bidi_Control is a supported property");
    let scalars: String = (0..=u32::from(char::MAX))
        .filter_map(char::from_u32)
        .collect();
    let controls: String = bidi
        .find_iter(&scalars)
        .map(|found| found.as_str())
        .collect();
    assert_eq!(controls.chars().count(), 12);
    assert_eq!(strip_bidi_controls(&format!("앞{controls}뒤")), "앞뒤");
}

#[test]
fn keeps_other_unicode() {
    assert_eq!(strip_bidi_controls(OTHER_UNICODE), OTHER_UNICODE);
}

#[test]
fn removes_controls_without_changing_surrounding_text() {
    assert_eq!(
        strip_bidi_controls(INTERLEAVED_CONTROLS),
        "가나다라마바사아자차카타파"
    );
}
