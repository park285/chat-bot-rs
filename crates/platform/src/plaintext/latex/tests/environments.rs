use crate::plaintext::latex::render_latex;
use crate::plaintext::tests::{Case, assert_renders, assert_unchanged};

const COMMENTS_AND_ROW_CONTROLS: &[Case] = &[
    (
        "$\\begin{pmatrix}1&2% & bogus\n\\\\3&4\\end{pmatrix}$",
        "( (1, 2); (3, 4) )",
    ),
    (
        "\\begin{align}a&=b% \\\\c&=d\n\\\\e&=f\\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ e = f\n└────────────",
    ),
    (
        "\\begin{align}a&=b% } \\end{align}\n\\\\c&=d\\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{align}a&=b\\[2pt]c&=d\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{align}a&=b\\*[-.5em]c&=d\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{align}a&=b\\*c&=d\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{align}a&=b\\ [x]&=d\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ [x] = d\n└────────────",
    ),
    (
        r"\begin{pmatrix}1&2\\[1ex]3&4\end{pmatrix}",
        "( (1, 2); (3, 4) )",
    ),
    (
        r"\begin{pmatrix}\text{a\%b}&2\\3&4\end{pmatrix}",
        "( ((a%b), 2); (3, 4) )",
    ),
    ("$\\frac% ignored\n{1}{2}$", "1/2"),
    ("$\\sin% ignored\nx$", "sin x"),
    ("$a% ignored\nb$", "ab"),
    (
        "\\begin{align}a&=b\\\\% ignored\n[2pt]c&=d\\end{align}",
        "┌─ align ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
];

const ADDITIONAL_COMMANDS: &[Case] = &[
    (r"$\sin{x}$", "sin x"),
    (r"$\sin(x)$", "sin(x)"),
    (r"$\sin^{2}{x}$", "sin² x"),
    (r"$2\sin\theta$", "2 sin θ"),
    (r"$\log_{2}{8}$", "log₂ 8"),
    (r"$\operatorname{rank}A$", "rank A"),
    (r"$\operatorname*{arg max}_{x}f(x)$", "arg max[ₓ] f(x)"),
    (r"$\sum\limits_{i=1}^{n}a_i$", "∑[ⁿᵢ₌₁] aᵢ"),
    (r"$\sum\nolimits_{i=1}^{n}a_i$", "∑ᵢ₌₁ⁿ aᵢ"),
    (r"$\int\limits_0^1f(x)dx$", "∫[¹₀] f(x)dx"),
    (r"$\lim\displaylimits_{x\to0}f(x)$", "lim[_(x → 0)] f(x)"),
    (r"$\tfrac{1}{2}$", "1/2"),
    (r"$\cfrac{1}{1+\cfrac[r]{2}{3}}$", "1/(1 + 2/3)"),
    (r"$\cfrac[l]{1}{2}$", "1/2"),
    (r"$\rho+\psi+\zeta+\varphi$", "ρ + ψ + ζ + ϕ"),
    (
        r"$\eta+\iota+\kappa+\nu+\xi+\tau+\upsilon+\chi$",
        "η + ι + κ + ν + ξ + τ + υ + χ",
    ),
    (
        r"$\Xi+\Upsilon+\Psi+\vartheta+\varrho+\varsigma+\varpi$",
        "Ξ + Υ + Ψ + ϑ + ϱ + ς + ϖ",
    ),
    (r"$\left\langle x,y\right\rangle$", "⟨x,y⟩"),
    (
        r"\begin{cases}1&x>0\\0&\text{그 외}\end{cases}",
        "┌─ cases ─────\n\n\n│ 1 if x > 0\n│ 0 그 외\n└────────────",
    ),
    (
        r"\begin{cases}1&\text{if }x>0\\0&\text{otherwise}\end{cases}",
        "┌─ cases ─────\n\n\n│ 1 if x > 0\n│ 0 otherwise\n└────────────",
    ),
];

const ADDITIONAL_ENVIRONMENTS: &[Case] = &[
    (r"\begin{equation}a=b\end{equation}", "a = b"),
    (
        r"\begin{equation*}\begin{split}a&=b\\&=c\end{split}\end{equation*}",
        "┌─ split ─────\n\n\n│ a = b\n│ = c\n└────────────",
    ),
    (
        r"\begin{split}a&=b\\&=c\end{split}",
        "┌─ split ─────\n\n\n│ a = b\n│ = c\n└────────────",
    ),
    (
        r"\begin{gathered}[b]a=b\\c=d\end{gathered}",
        "┌─ gathered ─────\n\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{multline}a+b\\+c\end{multline}",
        "┌─ multline ─────\n\n\n│ a + b\n│ + c\n└────────────",
    ),
    (
        r"\begin{multline*}a+b\\+c\end{multline*}",
        "┌─ multline ─────\n\n\n│ a + b\n│ + c\n└────────────",
    ),
    (
        r"\begin{alignat}{2}a&=b&c&=d\end{alignat}",
        "┌─ alignat ─────\n\n\n│ a = b ; c = d\n└────────────",
    ),
    (
        r"\begin{aligned}a&=b&c&=d\end{aligned}",
        "┌─ aligned ─────\n\n\n│ a = b ; c = d\n└────────────",
    ),
    (
        r"\begin{alignat*}{1}a&=b\end{alignat*}",
        "┌─ alignat ─────\n\n\n│ a = b\n└────────────",
    ),
    (
        r"\begin{alignedat}[t]{1}a&=b\end{alignedat}",
        "┌─ alignedat ─────\n\n\n│ a = b\n└────────────",
    ),
    (r"\begin{array}[c]{lr}1&2\\3&4\end{array}", "(1, 2); (3, 4)"),
    (
        r"\begin{array}{lr}1&2\\ [2pt]3&4\end{array}",
        "(1, 2); (3, 4)",
    ),
    (
        r"\begin{array}{lr}1&2\\ * [2pt]3&4\end{array}",
        "(1, 2); (3, 4)",
    ),
    (
        r"\begin{pmatrix}1&2\\ [x]&4\end{pmatrix}",
        "( (1, 2); ([x], 4) )",
    ),
    (r"\begin{matrix}1&2\\3&4\end{matrix}", "(1, 2); (3, 4)"),
    (
        r"\begin{smallmatrix}1&2\\3&4\end{smallmatrix}",
        "(1, 2); (3, 4)",
    ),
    (
        r"\begin{Bmatrix}1&2\\3&4\end{Bmatrix}",
        "{ (1, 2); (3, 4) }",
    ),
    (
        r"\begin{vmatrix}1&2\\3&4\end{vmatrix}",
        "| (1, 2); (3, 4) |",
    ),
    (
        r"\begin{Vmatrix}1&2\\3&4\end{Vmatrix}",
        "‖ (1, 2); (3, 4) ‖",
    ),
    (
        r"\begin{pmatrix}\begin{matrix}1&2\\3&4\end{matrix}&5\\6&7\end{pmatrix}",
        "( (((1, 2); (3, 4)), 5); (6, 7) )",
    ),
];

const UNSUPPORTED_OPTIONS: &[&str] = &[
    r"\begin{align}a&=b\\[x]c&=d\end{align}",
    r"\begin{align}a&=b\\[2pt c&=d\end{align}",
    r"\begin{align}a&=b\\[\baselineskip]c&=d\end{align}",
    r"\begin{alignedat}[x]{1}a&=b\end{alignedat}",
    r"\begin{alignedat}{0}a&=b\end{alignedat}",
    r"\begin{alignat}{99999999999999999999999}a&=b\end{alignat}",
    r"\begin{alignat}{1}a&=b&c&=d\end{alignat}",
    r"\begin{alignat}a&=b\end{alignat}",
    r"\begin{gathered}a&=b\end{gathered}",
    r"\begin{split}a&=b&c\end{split}",
    r"\begin{array}{c|c}1&2\end{array}",
    r"\begin{array}{*{2}{c}}1&2\end{array}",
    r"\begin{array}{c}1&2\end{array}",
    r"\begin{array}{}1\end{array}",
    r"\begin{equation}a=b\\c=d\end{equation}",
    r"$\cfrac[c]{1}{2}$",
    r"$\cfrac[l]{1}$",
    r"$\operatorname*{}x$",
    r"$x\limits_0^1$",
    r"$\sum\limitsUnknown_0^1$",
    r"$\begin{matrix}1&\unknown{2}\end{matrix}$",
    r"$\begin{matrix}1&2\end{pmatrix}$",
];

#[test]
fn comments_and_row_controls_render() {
    assert_renders(render_latex, COMMENTS_AND_ROW_CONTROLS);
}

#[test]
fn additional_commands_render() {
    assert_renders(render_latex, ADDITIONAL_COMMANDS);
}

#[test]
fn additional_environments_render() {
    assert_renders(render_latex, ADDITIONAL_ENVIRONMENTS);
}

#[test]
fn unsupported_options_preserve_entire_input() {
    assert_unchanged(render_latex, UNSUPPORTED_OPTIONS);
}
