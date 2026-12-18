use std::time::Duration;

use super::{Case, assert_renders, assert_unchanged, render_within, transported};
use crate::plaintext::render_math_markdown;

const EMPTY_LINK_DESTINATIONS: &[Case] = &[
    ("[x]()", "[x]()"),
    ("[]()", "[]()"),
    (r"[x]() 다음 $\frac12$", "[x]() 다음 1/2"),
];

const MATH_MEANING: &[Case] = &[
    (r"$\frac12\frac34$", "1/2 · 3/4"),
    (r"$2\frac34$", "2 3/4"),
    (r"$\sqrt[2]{9}=3$", "√9 = 3"),
    (r"$\sqrt[n+1]{x}$", "root[n + 1](x)"),
    (r"$\sqrt[\frac12]{x}$", "root[1/2](x)"),
    (r"$\sqrt[\sqrt[3]{n}]{x}$", "root[∛n](x)"),
    (r"$\overline{a+b}$", "overline(a + b)"),
    (r"$\vec{AB}$", "vec(AB)"),
    (r"$\|x\|$", "‖x‖"),
    (r"$\left\|x\right\|$", "‖x‖"),
    (r"$\mathbf{0}+0$", "𝟎 + 0"),
    (r"$\sum+\Sigma+\prod+\Pi$", "∑ + Σ + ∏ + Π"),
    (r"$\begin{pmatrix}a&b\end{pmatrix}$", "( (a, b) )"),
    (r"$\begin{pmatrix}a b\end{pmatrix}$", "( ((a b)) )"),
    (r"$\begin{pmatrix}&1\\0&\end{pmatrix}$", "( (, 1); (0, ) )"),
    (r"$\begin{pmatrix}1\\0\end{pmatrix}$", "( (1); (0) )"),
    (r"\begin{pmatrix}a\end{pmatrix}^2", "( (a) )²"),
    (r"$x^{\text{a b}}+x^{\text{ab}}$", "x^(a b) + xᵃᵇ"),
    (r"$x_{\text{a e}}+x_{\text{ae}}$", "x_(a e) + xₐₑ"),
    (r"$\text{A\&B}$", "A&B"),
    (r"$x+\$+y$", "x + $ + y"),
    (r"$\text{https://example.com}$", "https://example.com"),
    (r"$\text{value $x^2$}$", "value x²"),
    (r"$\text{한글 수식}$", "한글 수식"),
    (r"$\frac12$.", "1/2."),
    ("$x^2 $", "x²"),
    ("$x^2$와 $y^2$2개", "x²와 y²2개"),
    (r"가격 $5, 수식 $\frac12$", "가격 $5, 수식 1/2"),
    (r"$a\to b$", "a → b"),
    (r"$\lim_{n\to\infty}a_n$", "lim[_(n → ∞)] aₙ"),
    (r"$a\implies b\iff c$", "a ⇒ b ⟺ c"),
    (r"$\mathrm{kg}$", "kg"),
    (r"$f\colon A\rightarrow B$", "f: A → B"),
    ("\\[1 % +100\n+1=2\\]", "1 + 1 = 2"),
    (
        "[\n(1,2,3,\\dots,n)\\to(n,n-1,\\dots,1)\n]",
        "(1,2,3,…,n) → (n,n - 1,…,1)",
    ),
];

const INVALID_THROUGH_TRANSPORT: &[&str] = &[
    r"$\sqrt[\unknown{n}]{x}$",
    r"$\left(x+1$",
    r"$x+1\right)$",
    "$x^{}^2$",
    r"$\frac{1}{2$",
];

const NON_MATH: &[&str] = &[
    "[\n(\\frac12)+\\unknown{x}\n]",
    "[\n변수 foo_bar와 \\alpha를 사용\n]",
    "[ref]: /$x^2$/file\n\n[link][ref]",
    r"(C:\alpha\beta)",
    "원문 \0MATHCODE0\0와 `$x$`",
    "~~~tex\n$\\frac12$\n~~~",
    "> ~~~tex\n> $\\frac12$\n> ~~~",
    "- ~~~tex\n  $\\frac12$\n  ~~~",
    "> ```tex\n> $\\frac12$\n> ````",
];

const MARKER_FONTS: &[&str] = &["mathbf", "mathbb", "mathcal", "mathfrak"];

const MARKER_BODIES: &[&str] = &[r"\$5", "`x`", "[x](y)", "https://example.com "];

const MARKDOWN_TRANSPORT: &[Case] = &[
    (r"$\text{[x](y)}$", "[x](y)"),
    (r"$\text{**hello**}$", "**hello**"),
    (r"$\text{&amp;}$", "&amp;"),
    (r"$\text{0)}$", "0)"),
    (r"$\text{0.}$", "0."),
    ("$[a](x_q)$", "[a](x_(q))"),
    (r"$\mathbf{\$5}$", "$𝟓"),
    (r"\[\text{\# title}\]", "# title"),
    (
        r"$\text{https://example.com/a_b}$",
        "https://example.com/a_b",
    ),
];

const NORM_TABLE: &str = "| expr | meaning |\n| --- | --- |\n| $\\|x\\|$ | norm |";

const MISMATCHED_ENVIRONMENT: &str = r"$\begin{pmatrix}a\end{bmatrix}$";

const MARKER_SEEDS: &[&str] = &[
    r"$\mathbf{\$5}$",
    r"$\frac12$",
    "[\n\\alpha\n]",
    r"$\text{[x](y)}$",
    "[x]()",
    "[]()",
];

#[test]
fn empty_link_destinations_keep_following_math() {
    assert_renders(render_math_markdown, EMPTY_LINK_DESTINATIONS);
}

#[test]
fn repeated_incomplete_amount_formula_stays_literal() {
    assert_unchanged(render_math_markdown, &[&"$1{".repeat(100_000)]);
}

#[test]
fn math_meaning_survives_transport() {
    assert_renders(transported, MATH_MEANING);
}

#[test]
fn nested_environments_keep_structure() {
    for inner in ["pmatrix", "bmatrix"] {
        let input =
            format!(r"$\begin{{pmatrix}}\begin{{{inner}}}a&b\end{{{inner}}}&c\end{{pmatrix}}$");
        let got = render_math_markdown(&input);
        assert!(
            !got.contains(r"\begin") && got.contains("a, b") && got.contains(", c"),
            "{got:?}"
        );
    }
    assert_unchanged(transported, &[MISMATCHED_ENVIRONMENT]);
}

#[test]
fn invalid_math_and_non_math_stay_literal() {
    assert_unchanged(transported, INVALID_THROUGH_TRANSPORT);
    assert_unchanged(render_math_markdown, NON_MATH);
}

#[test]
fn fonts_never_emit_internal_markers() {
    for font in MARKER_FONTS {
        for body in MARKER_BODIES {
            let got = render_math_markdown(&format!(r"$\{font}{{{body}}}$"));
            assert!(
                !got.contains('\0') && !got.contains("MATHCODE"),
                "font={font} body={body:?} got={got:?}"
            );
        }
    }
}

#[test]
fn markdown_inside_math_survives_transport() {
    assert_renders(transported, MARKDOWN_TRANSPORT);
    let got = transported(NORM_TABLE);
    assert!(got.contains("‖x‖") && got.contains("norm"), "{got:?}");
}

#[test]
fn marker_seeds_finish_without_nul() {
    for seed in MARKER_SEEDS {
        let got = render_within(
            render_math_markdown,
            (*seed).to_owned(),
            Duration::from_secs(1),
        );
        assert!(
            got.is_some_and(|text| !text.contains('\0')),
            "seed={seed:?}"
        );
    }
}
