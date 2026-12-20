use crate::plaintext::latex::{
    normalize_loose_display_math_blocks, transform_loose_inline_latex_parens,
};
use crate::plaintext::tests::{BOUND, assert_renders, render_within};

fn unformatted_parens(input: &str) -> String {
    transform_loose_inline_latex_parens(input, str::to_owned)
}

#[test]
fn loose_display_block_is_wrapped() {
    assert_renders(
        normalize_loose_display_math_blocks,
        &[(
            "before\n[\n\\alpha + 1\n]\nafter",
            "before\n\\[\\alpha + 1\\]\nafter",
        )],
    );
}

#[test]
fn unclosed_display_brackets_stay_unchanged_in_bounded_time() {
    let input = "[\n".repeat(100_000);
    let got = render_within(normalize_loose_display_math_blocks, input.clone(), BOUND);
    assert!(
        got.as_deref() == Some(input.as_str()),
        "changed or exceeded {BOUND:?}"
    );
}

#[test]
fn nested_plain_parens_stay_literal() {
    assert_renders(
        unformatted_parens,
        &[(
            r"keep (plain (nested)) and render (\alpha + \beta)",
            "keep (plain (nested)) and render (α + β)",
        )],
    );
}

#[test]
fn unmatched_open_parens_stay_unchanged_in_bounded_time() {
    let input = "(".repeat(300_000);
    let got = render_within(unformatted_parens, input.clone(), BOUND);
    assert!(
        got.as_deref() == Some(input.as_str()),
        "changed or exceeded {BOUND:?}"
    );
}
