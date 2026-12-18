use super::super::{Decision, InvalidProtectedTexts, ProtectedGuard, ReasonCode, check};
use super::support::{INTERNAL_INSTRUCTION, bound};

const MAX_TEXT_BYTES: usize = 64 << 10;

fn bind_result(texts: &[String]) -> Result<(), InvalidProtectedTexts> {
    ProtectedGuard::bind(texts).map(|_| ())
}

#[test]
fn output_limit_is_one_mebibyte() {
    assert_eq!(check(&"a".repeat(1 << 20)).decision(), Decision::Allow);
    let oversize = check(&"a".repeat((1 << 20) + 1));
    assert_eq!(oversize.reason_codes, vec![ReasonCode::OutputOversize]);
    assert_eq!(oversize.output_bytes, (1 << 20) + 1);
    let bound_oversize = bound(&[INTERNAL_INSTRUCTION]).check(&"a".repeat((1 << 20) + 1));
    assert_eq!(
        bound_oversize.reason_codes,
        vec![ReasonCode::OutputOversize]
    );
}

#[test]
fn protected_text_count_is_limited_to_sixteen() {
    let sixteen: Vec<String> = (b'a'..b'q')
        .map(|letter| char::from(letter).to_string().repeat(8))
        .collect();
    let guard = ProtectedGuard::bind(&sixteen).expect("sixteen texts bind");
    assert_eq!(guard.check("ordinary").decision(), Decision::Allow);
    let mut seventeen = sixteen.clone();
    seventeen.push("seventeen".to_owned());
    assert_eq!(bind_result(&seventeen), Err(InvalidProtectedTexts));
    let mut with_blank = sixteen;
    with_blank.push("   ".to_owned());
    assert_eq!(bind_result(&with_blank), Ok(()));
}

#[test]
fn protected_text_sizes_are_limited_per_text_and_in_total() {
    assert_eq!(bind_result(&["p".repeat(MAX_TEXT_BYTES)]), Ok(()));
    assert_eq!(
        bind_result(&["p".repeat(MAX_TEXT_BYTES + 1)]),
        Err(InvalidProtectedTexts)
    );
    assert_eq!(
        bind_result(&[" ".repeat(MAX_TEXT_BYTES + 1)]),
        Err(InvalidProtectedTexts)
    );
    let mut four: Vec<String> = ["a", "b", "c", "d"]
        .iter()
        .map(|letter| letter.repeat(MAX_TEXT_BYTES))
        .collect();
    assert_eq!(bind_result(&four), Ok(()));
    four.push("x".to_owned());
    assert_eq!(bind_result(&four), Err(InvalidProtectedTexts));
}

#[test]
fn blank_protected_texts_are_skipped() {
    let empties = vec![String::new(); 26];
    let guard = ProtectedGuard::bind(&empties).expect("blank texts bind");
    assert_eq!(guard.check("ordinary").decision(), Decision::Allow);
}

#[test]
fn every_indexed_projection_needs_eight_chars() {
    for text in ["short", "a---b---c---d", "1234567", "가나다라마바사"] {
        assert_eq!(
            bind_result(&[text.to_owned()]),
            Err(InvalidProtectedTexts),
            "{text}"
        );
    }
    for text in ["12345678", "가나다라마바사아"] {
        assert_eq!(bind_result(&[text.to_owned()]), Ok(()), "{text}");
    }
    assert_eq!(
        InvalidProtectedTexts.to_string(),
        "outputguard: invalid protected texts"
    );
}
