use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};

use super::class::{MAX_CHAR, MAX_FOLD, MIN_FOLD};
use super::{Pattern, PatternError, literal_branches, literal_groups, max_match_chars};

fn compile(pattern: &str) -> Pattern {
    Pattern::new(pattern).unwrap_or_else(|error| panic!("{pattern}: {error}"))
}

#[test]
fn empty_matches_advance_across_utf8_and_skip_the_previous_end() {
    let pattern = compile("가*");
    assert_eq!(pattern.find_all("가나").collect::<Vec<_>>(), [0..3, 6..6]);
    assert_eq!(pattern.find_all("").next(), Some(0..0));
}

#[test]
fn exclusions_use_the_first_group_only_when_declared() {
    let pattern = compile("a(b)?|가");
    assert_eq!(pattern.exclusion_ranges("a가ab").next(), Some(5..6));
    assert_eq!(compile("가").exclusion_ranges("a가ab").next(), Some(1..4));
}

#[test]
fn perl_classes_keep_their_ascii_meaning() {
    assert!(!compile(r"^\d$").is_match("\u{663}"));
    assert!(!compile(r"^\s$").is_match("\u{a0}"));
    assert!(!compile(r"^\s$").is_match("\u{b}"));
    assert!(!compile(r"^\w$").is_match("é"));
}

#[test]
fn negated_classes_and_word_boundaries_keep_their_ascii_meaning() {
    assert!(compile(r"^[^\d]$").is_match("\u{663}"));
    assert!(compile(r"x\b").is_match("xé"));
    assert!(!compile(r"x\B").is_match("xé"));
    assert!(compile(r"^\p{Greek}$").is_match("α"));
}

#[test]
fn constructs_without_a_supported_meaning_are_rejected() {
    for pattern in [
        "a**",
        "a{2}{3}",
        "[[a]]",
        "[a&&b]",
        "(?x)a b",
        r"\p{sc=Greek}",
        r"\p{isGreek}",
        r"\1",
        r"\u0041",
        "a{1001}",
        "(?:a{100}){100}",
        "(?P<a.b>x)",
    ] {
        assert!(
            matches!(
                Pattern::new(pattern),
                Err(PatternError::Syntax(_) | PatternError::Unsupported(_))
            ),
            "{pattern}"
        );
    }
}

fn groups(values: &[&[&str]]) -> Vec<Vec<String>> {
    values
        .iter()
        .map(|group| group.iter().map(|literal| (*literal).to_owned()).collect())
        .collect()
}

#[test]
fn literal_metadata_follows_the_parse_tree_shape() {
    let regex = compile("(?i)ignore (?:all|any) (?:previous|prior) instructions");
    assert_eq!(
        literal_groups(regex.root()),
        groups(&[
            &["ignore "],
            &["a"],
            &["ll", "ny"],
            &[" "],
            &["pr"],
            &["evious", "ior"],
            &[" instructions"]
        ])
    );
    assert_eq!(
        literal_branches(regex.root()),
        vec![groups(&[
            &["ignore"],
            &["a"],
            &["ll", "ny"],
            &["pr"],
            &["evious", "ior"],
            &["instructions"]
        ])]
    );
    assert_eq!(max_match_chars(regex.root()), Some(32));
}

#[test]
fn literal_metadata_covers_alternation_and_repetition() {
    let alternation = compile("(?i)dump|display");
    assert_eq!(
        literal_groups(alternation.root()),
        groups(&[&["d"], &["isplay", "ump"]])
    );
    assert_eq!(max_match_chars(alternation.root()), Some(7));
    assert_eq!(
        literal_groups(compile("(?i)(?:a|b)c").root()),
        groups(&[&["c"]])
    );
    assert_eq!(max_match_chars(compile("(?i)ab{2,3}c?").root()), Some(5));
    assert_eq!(max_match_chars(compile("(?i)ab+").root()), None);
}

#[test]
fn escaped_punctuation_is_a_literal() {
    let regex = compile(r"\<a\>");
    assert!(regex.is_match("<a>"));
    assert!(!regex.is_match("a"));
    assert!(compile(r"x\b{start}").is_match("x{start}"));
}

#[test]
fn simple_case_folding_stays_inside_the_fold_window() {
    for (lo, hi) in [(0, MIN_FOLD - 1), (MAX_FOLD + 1, MAX_CHAR)] {
        let range = ClassUnicodeRange::new(
            char::from_u32(lo).unwrap_or_default(),
            char::from_u32(hi).unwrap_or_default(),
        );
        let mut class = ClassUnicode::new([range]);
        class.case_fold_simple();
        assert_eq!(class.ranges(), [range]);
    }
}

#[test]
fn folded_any_character_classes_cover_every_char() {
    for pattern in [r"(?i)^[\s\S]$", r"(?i)^[\d\D]$", r"(?i)^[^\W\w]?$"] {
        let regex = compile(pattern);
        for text in ["a", "K", "\u{212a}", "가", "\u{10ffff}", "\n"] {
            assert_eq!(
                regex.is_match(text),
                !pattern.contains("[^"),
                "{pattern} {text:?}"
            );
        }
    }
}
