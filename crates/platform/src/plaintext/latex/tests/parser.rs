use crate::plaintext::latex::expression::Parser;
use crate::plaintext::latex::render_latex;
use crate::plaintext::latex::value::MAX_MATH_DEPTH;
use crate::plaintext::tests::{Case, assert_renders, assert_unchanged};

const MEANING_AND_UNKNOWN: &[Case] = &[
    (r"$\frac{a}{b}^2$", "(a/b)²"),
    ("$x^{a+b}$", "xᵃ⁺ᵇ"),
    ("$x_q+x_Q$", "x_(q) + x_(Q)"),
    (r"$\text{foo_bar}$", "foo_bar"),
    (r"$\unknown{x}+\alpha$", r"$\unknown{x}+\alpha$"),
    (r"\[\frac{1}\]", r"\[\frac{1}\]"),
    (r"$\frac12$", "1/2"),
    (r"$\sqrt[3]{x}$", "∛x"),
    (r"$\int_0^1 x dx$", "∫₀¹ x dx"),
    (r"$\frac{a}{\frac{b}{c}}$", "a/(b/c)"),
];

const FUZZ_SEEDS: &[&str] = &[
    r"$\frac12$",
    r"\left\{x\right\}",
    "x^A",
    r"\begin{align}a&<b\end{align}",
    r"\unknown{x}",
    r"\text{a_b}",
    "\\begin{pmatrix}1&2% & ignored\n\\\\[2pt]3&4\\end{pmatrix}",
    r"\begin{alignedat}[b]{2}a&=b&c&=d\end{alignedat}",
    r"$\operatorname*{arg max}\limits_{x}\cfrac[l]{1}{2}$",
    r"\begin{array}{c|c}a&b\end{array}",
];

#[test]
fn parser_preserves_meaning_and_unknown_input() {
    assert_renders(render_latex, MEANING_AND_UNKNOWN);
}

#[test]
fn depth_limit_preserves_original() {
    let radicals = format!("${}1{}$", r"\sqrt{".repeat(128), "}".repeat(128));
    let delimiters = format!("${}{}", r"\left".repeat(128), r"\{x\right\}$");
    assert_unchanged(render_latex, &[&radicals, &delimiters]);
}

#[test]
fn negated_operand_consumes_depth() {
    let shallow = Parser::at(r"\not=", 0)
        .atom(MAX_MATH_DEPTH - 1)
        .map(|value| value.text.trim().to_owned());
    assert_eq!(shallow, Ok("≠".to_owned()));
    assert!(Parser::at(r"\not=", 0).atom(MAX_MATH_DEPTH).is_err());
}

#[test]
fn fuzz_seeds_stay_bounded_and_unknown_wrapper_stays_literal() {
    for seed in FUZZ_SEEDS {
        let got = render_latex(seed);
        assert!(
            got.len() <= seed.len() * 32 + 128,
            "seed={seed:?} output={}",
            got.len()
        );
        let unknown = format!(r"\UnknownCommand{{{seed}}}");
        assert_unchanged(render_latex, &[&unknown]);
    }
}
