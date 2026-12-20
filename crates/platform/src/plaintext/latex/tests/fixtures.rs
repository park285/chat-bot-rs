use crate::plaintext::latex::render_latex;
use crate::plaintext::tests::{Case, assert_renders, assert_unchanged};

const UPSTREAM_FIXTURES: &[Case] = &[
    (r"$\frac{x+1}{\sqrt{2}}$", "(x + 1)/√2"),
    (r"$\boxed{x_1^2}$", "[x₁²]"),
    (
        r"$\mathbf{ABC}+\mathbb{R}+\mathcal{F}+\mathfrak{g}$",
        "𝐀𝐁𝐂 + ℝ + ℱ + 𝔤",
    ),
    (r"$\vec{x}+\overline{AB}$", "x\u{20d7} + A\u{304}B\u{304}"),
    (
        r"$\sum_{i=1}^{n} i + \prod_{k=1}^{m} k$",
        "∑[ⁿᵢ₌₁] i + ∏[ᵐₖ₌₁] k",
    ),
    (
        "\\begin{align}\na&=b+c\\\\\nd&=e-f\n\\end{align}",
        "┌─ align ─────\n\n\n│ a = b + c\n│ d = e - f\n└────────────",
    ),
    (
        "\\begin{gather}\na=b\\\\\nc=d\n\\end{gather}",
        "┌─ gather ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        "\\begin{cases}\nx^2 & x>0\\\\\n0 & x\\le 0\n\\end{cases}",
        "┌─ cases ─────\n\n\n│ x² if x > 0\n│ 0 if x ≤ 0\n└────────────",
    ),
    (
        r"$\begin{pmatrix}a & b\\ c & d\end{pmatrix}$",
        "( (a, b); (c, d) )",
    ),
];

const ALIGNED_CHAIN: &[Case] = &[(
    "\\[\n\\begin{aligned}\n1+1\n&=1+S(0)\\\\\n&=S(1+0)\\\\\n&=S(1)\\\\\n&=2\n\\end{aligned}\n\\]",
    "┌─ aligned ─────\n\n\n│ 1 + 1 = 1 + S(0)\n│ = S(1 + 0)\n│ = S(1)\n│ = 2\n└────────────",
)];

const INVALID_ALIGNED: &[&str] = &[
    r"\[\begin{aligned}a&=b\end{align}\]",
    r"\[\begin{aligned}a&=\unknown{b}\end{aligned}\]",
    r"\[\begin{aligned}[x]a&=b\end{aligned}\]",
    r"\[\begin{aligned}[ta&=b\end{aligned}\]",
];

const POSITIONED_ALIGNED: &str = "┌─ aligned ─────\n\n\n│ a = b\n│ c = d\n└────────────";

#[test]
fn upstream_fixtures_render() {
    assert_renders(render_latex, UPSTREAM_FIXTURES);
}

#[test]
fn aligned_equation_chain_renders_as_frame() {
    assert_renders(render_latex, ALIGNED_CHAIN);
}

#[test]
fn invalid_aligned_environment_stays_literal() {
    assert_unchanged(render_latex, INVALID_ALIGNED);
}

#[test]
fn aligned_position_is_not_equation_content() {
    for position in ["t", "b", "c"] {
        let input = format!(r"\[\begin{{aligned}}[{position}]a&=b\\c&=d\end{{aligned}}\]");
        assert_renders(render_latex, &[(&input, POSITIONED_ALIGNED)]);
    }
}
