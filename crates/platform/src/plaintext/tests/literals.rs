use super::{assert_unchanged, transported};
use crate::plaintext::render_math_markdown;

const UNCHANGED: &[&str] = &[
    "\0CODE0\0",
    "````text\nbefore\n```go\nx\n```\nafter\n\n\n````",
    "``first\n# heading\n[link](https://example.com)\n~~literal~~``",
    "`before\n```tex\n\\frac{1}{2}\n```\nafter`",
];

const MALFORMED_THROUGH_TRANSPORT: &[&str] = &[
    "[\n\\frac{1}\n]",
    r"\(\unknown{x}+\alpha\)",
    r"\[\unknown{x}+\alpha\]",
];

const CODE_SEEDS: &[&str] = &[
    r"$\frac12$",
    "~~~\n`$x$`\n~~~",
    "`a`",
    "\0MATHCODE0\0",
    "\r\n## title",
];

fn fenced(input: &str) -> String {
    let (mut width, mut run) = (3, 0);
    for ch in input.chars() {
        run = if ch == '`' { run + 1 } else { 0 };
        width = width.max(run + 1);
    }
    let fence = "`".repeat(width);
    format!("{fence}\n{input}\n{fence}")
}

#[test]
fn nul_framing_nested_fences_and_multiline_code_stay_literal() {
    assert_unchanged(render_math_markdown, UNCHANGED);
}

#[test]
fn malformed_math_survives_transport() {
    assert_unchanged(transported, MALFORMED_THROUGH_TRANSPORT);
}

#[test]
fn fenced_code_seeds_stay_literal() {
    for seed in CODE_SEEDS {
        assert_unchanged(render_math_markdown, &[&fenced(seed)]);
    }
}
