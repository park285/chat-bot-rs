use super::{Pattern, PatternError, literal_branches, literal_groups, max_match_chars};
use std::assert_matches;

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
fn patterns_that_could_split_a_character_are_rejected() {
    assert_matches!(Pattern::new("(?-u:.)"), Err(PatternError::Syntax(_)));
    assert!(compile(r"(?-u:\b)가").is_match("a가"));
}

fn groups(values: &[&[&str]]) -> Vec<Vec<String>> {
    values
        .iter()
        .map(|group| group.iter().map(|literal| (*literal).to_owned()).collect())
        .collect()
}

#[test]
fn literal_metadata_ignores_case_folding() {
    let regex = compile("(?i)ignore (?:all|any) (?:previous|prior) instructions");
    assert!(regex.is_match("IGNORE any Previous instructions"));
    assert_eq!(
        literal_groups(regex.unfolded()),
        groups(&[
            &["ignore "],
            &["all", "any"],
            &[" "],
            &["previous", "prior"],
            &[" instructions"]
        ])
    );
    assert_eq!(
        literal_branches(regex.unfolded()),
        vec![groups(&[
            &["ignore"],
            &["all", "any"],
            &["previous", "prior"],
            &["instructions"]
        ])]
    );
    assert_eq!(max_match_chars(regex.hir()), Some(32));
}

#[test]
fn literal_metadata_covers_alternation_and_repetition() {
    let alternation = compile("(?i)dump|display");
    assert_eq!(
        literal_groups(alternation.unfolded()),
        groups(&[&["display", "dump"]])
    );
    assert_eq!(max_match_chars(alternation.hir()), Some(7));
    assert_eq!(
        literal_groups(compile("(?i)(?:a|b)c").unfolded()),
        groups(&[&["c"]])
    );
    assert_eq!(
        literal_groups(compile("(?:가|[나다])라").unfolded()),
        groups(&[&["라"]])
    );
    assert_eq!(max_match_chars(compile("(?i)ab{2,3}c?").hir()), Some(5));
    assert_eq!(max_match_chars(compile("(?i)ab+").hir()), None);
}
