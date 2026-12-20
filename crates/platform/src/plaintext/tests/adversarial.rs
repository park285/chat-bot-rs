use super::{Case, assert_renders, assert_unchanged, transported};
use crate::plaintext::latex::render_latex;
use crate::plaintext::{render_math_markdown, render_plain_after_mention};

const MARKDOWN_CASES: &[Case] = &[
    ("~~~tex\n$\\frac{1}{2}$\n~~~", "~~~tex\n$\\frac{1}{2}$\n~~~"),
    ("```tex\n$\\frac{1}{2}$", "```tex\n$\\frac{1}{2}$"),
    (r"    $\frac{1}{2}$", r"    $\frac{1}{2}$"),
    (r"``a` $\frac{1}{2}$``", r"``a` $\frac{1}{2}$``"),
    (
        "````tex\n```\n$\\frac{1}{2}$\n```",
        "````tex\n```\n$\\frac{1}{2}$\n```",
    ),
    (
        "[link](https://example.com/$foo$/item)",
        "[link](https://example.com/$foo$/item)",
    ),
    (r"\$x\$", r"\$x\$"),
    ("$.50 or $.75", "$.50 or $.75"),
    (
        r"(변수 foo_bar와 \alpha를 사용)",
        "(변수 foo_bar와 α를 사용)",
    ),
    ("`[x](https://example.com)`", "`[x](https://example.com)`"),
    ("`~~x~~`", "`~~x~~`"),
    (
        "[x](https://example.com/a_(b))",
        "[x](https://example.com/a_(b))",
    ),
    (r"$\frac{5\cdot4}{2}=10$", "(5 · 4)/2 = 10"),
    ("```tex\n$\\frac{1}{2}$\n```", "```tex\n$\\frac{1}{2}$\n```"),
];

const LATEX_CASES: &[Case] = &[
    (r"\cdots", "…"),
    (r"\left(x+1\right)", "(x + 1)"),
    (r"\int_0^1 x dx", "∫₀¹ x dx"),
    (r"\left\{a,b\right\}", "{a,b}"),
    ("x^A", "xᴬ"),
    ("x_q", "x_(q)"),
    (r"\frac{a}{bc}", "a/(bc)"),
    (
        r"\begin{align}a&<b\end{align}",
        "┌─ align ─────\n\n\n│ a < b\n└────────────",
    ),
    (r"\unknown{x}", r"\unknown{x}"),
    (r"\frac{1}", r"\frac{1}"),
];

const UNSUPPORTED_THROUGH_TRANSPORT: &[&str] = &[
    r"$\unknown{(\frac{1}{2})}$",
    r"$$\unknown{(\frac{1}{2})}$$",
    r"\[\unknown{(\frac{1}{2})}\]",
];

const NESTED_LITERALS: &[&str] = &[
    "[x](https://example.com/`item`)",
    "`[x](https://example.com/item)`",
];

const NESTED_MATRICES: &[&str] = &[
    r"$$\begin{pmatrix}1&2\\3&4\end{pmatrix}$$",
    r"\[\begin{pmatrix}1&2\\3&4\end{pmatrix}\]",
];

const URL_LABEL: &str = "[https://example.com/x](https://example.com/y)";

const CODE_DESTINATION: &str = "[x](https://example.com/`item`)";

#[test]
fn markdown_keeps_code_links_and_meaning() {
    assert_renders(render_math_markdown, MARKDOWN_CASES);
}

#[test]
fn latex_renders_meaning_or_stays_literal() {
    assert_renders(render_latex, LATEX_CASES);
}

#[test]
fn large_formula_renders_without_truncation() {
    for size in [4096, 8192, 16_384, 32_768, 87_381] {
        let input = format!("${}$", r"\frac{1}{2}+".repeat(size));
        let want = "1/2 + ".repeat(size);
        assert!(
            render_math_markdown(&input) == want.trim(),
            "{size} fractions were truncated or changed"
        );
    }
}

#[test]
fn unsupported_math_and_nested_literals_survive() {
    assert_unchanged(transported, UNSUPPORTED_THROUGH_TRANSPORT);
    assert_unchanged(render_math_markdown, NESTED_LITERALS);
}

#[test]
fn plain_link_keeps_code_destination_without_internal_markers() {
    let got = render_plain_after_mention(CODE_DESTINATION, "alice");
    assert!(
        !got.contains('\0') && got.contains("https://example.com/`item`"),
        "{got:?}"
    );
}

#[test]
fn nested_matrix_and_url_label() {
    for input in NESTED_MATRICES {
        assert_eq!(
            render_math_markdown(input).trim(),
            "( (1, 2); (3, 4) )",
            "input={input:?}"
        );
    }
    assert_unchanged(render_math_markdown, &[URL_LABEL]);
}
