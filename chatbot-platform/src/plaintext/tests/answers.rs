use super::{BOUND, Case, assert_renders, render_within};
use crate::plaintext::render_math_markdown;

const ANSWER_REGRESSIONS: &[Case] = &[
    (
        "\\[\n\\frac{\\log n}{\\sqrt n}\\longrightarrow0\n\\]\n\n오른쪽도\n\n\\[\n(2n)^{1/(2\\sqrt n)}\n=\\exp\\left(\\frac{\\log2+\\log n}{2\\sqrt n}\\right)\n\\longrightarrow1\n\\]",
        "\n(log n)/√n → 0\n\n\n오른쪽도\n\n\n(2n)^(1/(2√n)) = exp((log 2 + log n)/(2√n)) → 1\n",
    ),
    (
        r"\(a \ne b\), \(a \equiv b \pmod{n}\), \(X \sim N(\mu,\sigma^2)\), \(P(A \mid B)\), \(a \not= b\)",
        "a ≠ b, a ≡ b (mod n), X ∼ N(μ,σ²), P(A ∣ B), a ≠ b",
    ),
    (
        r"\(f \circ g\), \(30^\circ\), \(A \setminus B\), \(\neg p\), \(\bigcup_{i} A_i\), \(A^\top\)",
        r"f ∘ g, 30°, A ∖ B, ¬ p, ⋃\[ᵢ\] Aᵢ, Aᵀ",
    ),
    (
        r"\(\max(a,b)\), \(\arg\max f\), \(\gcd(a,b)\), \(\arcsin x\), \(a \bmod n\)",
        "max(a,b), arg max f, gcd(a,b), arcsin x, a mod n",
    ),
    (
        r"\(\lfloor x \rfloor\), \(\big( x \big)\), \(a\:b\), \(a\hspace{1em}b\)",
        "⌊ x ⌋, ( x ), a b, a b",
    ),
    (
        r"\(\textbf{v}\), \(\boldsymbol{v}\), \(\text{\textbf{a} b}\)",
        "v, 𝐯, a b",
    ),
    (
        r"\(\overset{def}{=}\), \(\underset{x}{\arg\min}\), \({n \choose k}\), \({a \over b}\), \(x = 1 \tag{1}\)",
        r"\=ᵈᵉᶠ, arg minₓ, C(n, k), (a/b), x = 1 (1)",
    ),
    (
        r"\(\ce{2H2 + O2 -> 2H2O}\), \(\ce{SO4^2-}\)",
        "2H₂ + O₂ → 2H₂O, SO₄²⁻",
    ),
    ("\\[\na = b \\\\\nc = d\n\\]", "\na = b\nc = d\n"),
    (
        "할인율은 \\(20%\\)이고 확률은 $50%$\n\\[\nP = 30%\n\\]",
        "할인율은 20%이고 확률은 50%\n\nP = 30%\n",
    ),
    (
        r"\([0, 1)\), \((0, 1]\), \(x \in [a, b)\)",
        r"\[0, 1), (0, 1\], x ∈ \[a, b)",
    ),
    (
        r"\(|\frac{a}{b}|\), \(\left|\frac{1}{2}\right|\), \(\frac{1}{2}\%\)",
        r"\|a/b\|, \|1/2\|, 1/2%",
    ),
    (
        r"\(x = -1\), \(f(-3)\), \(x = \frac{-b \pm \sqrt{b^2-4ac}}{2a}\), \(\pm\sqrt{2}\)",
        "x = -1, f(-3), x = (-b ± √(b² - 4ac))/(2a), ±√2",
    ),
    (
        r"\(\sqrt{2}\), \(\sqrt{x+1}\), \(\sqrt{2}x\), \(2\sqrt{3}\)",
        "√2, √(x + 1), √2 · x, 2√3",
    ),
    (
        r"\(x := 1\), \(\overline{AB} = 5\), \(\overrightarrow{AB}\)",
        "x := 1, A\u{304}B\u{304} = 5, vec(AB)",
    ),
    (
        r"값은 $$x^2$$ 입니다. 따라서\[x=1\]입니다.",
        "값은 x² 입니다. 따라서x = 1입니다.",
    ),
    (
        "| 식 | 값 |\n|---|---|\n| $$x^2$$ | 1 |",
        "| 식 | 값 |\n|---|---|\n| x² | 1 |",
    ),
    (
        r"참고 문헌 \[1\]과 \[2, 3\], 함수 f\(x\)는 증가, \(주의\) 표시",
        r"참고 문헌 \[1\]과 \[2, 3\], 함수 f(x)는 증가, (주의) 표시",
    ),
    (
        r"분수는 (\frac 명령)이고 (\alpha 값)입니다.",
        r"분수는 (\frac 명령)이고 (α 값)입니다.",
    ),
    (
        "\\[\nf(x)=\\begin{cases} x & x \\ge 0 \\\\ -x & x < 0 \\end{cases}\n\\]",
        "\nf(x) = ┌─ cases ─────\n\n\n│ x if x ≥ 0\n│ -x if x < 0\n└────────────\n",
    ),
];

const DOLLAR_PROSE: &[Case] = &[
    ("범위는 $5~$10입니다.", "범위는 $5~$10입니다."),
    ("차액은 $5 - $3 = $2입니다.", "차액은 $5 - $3 = $2입니다."),
    (
        "요금은 $100/월이고 프로는 $200/월입니다.",
        "요금은 $100/월이고 프로는 $200/월입니다.",
    ),
    ("합계 $1,000 + $500 = $1,500", "합계 $1,000 + $500 = $1,500"),
    (
        "$TSLA 주가는 $250입니다. $AAPL와 $TSLA",
        "$TSLA 주가는 $250입니다. $AAPL와 $TSLA",
    ),
    ("환경 변수 $PATH와 $HOME", "환경 변수 $PATH와 $HOME"),
    (
        r"가격은 $5 달러이고 \(x^2\)는 $10 달러",
        "가격은 $5 달러이고 x²는 $10 달러",
    ),
    (
        "가격은 $5이고 $x^2$는 $10 입니다.",
        "가격은 $5이고 x²는 $10 입니다.",
    ),
];

const UNCLOSED_DELIMITERS: &[Case] = &[
    (
        "식 \\(x^2 은 이렇습니다.\n\n**굵게**\n\n## 제목",
        "식 \\(x^2 은 이렇습니다.\n\n**굵게**\n\n## 제목",
    ),
    (
        "식 \\(x^2 은 이렇습니다.\n\n그리고 \\(\\alpha\\)와 $\\frac{1}{2}$",
        "식 \\(x^2 은 이렇습니다.\n\n그리고 α와 1/2",
    ),
    (
        r"LaTeX 문서는 \begin{document}로 시작합니다. **굵게** \(\alpha\)",
        r"LaTeX 문서는 \begin{document}로 시작합니다. **굵게** α",
    ),
    (
        "그러면\n[\n\\alpha\n\n본문 \\(\\beta\\)",
        "그러면\n[\n\\alpha\n\n본문 β",
    ),
];

const KOREAN_MARKDOWN: &[Case] = &[
    (
        "기간은 3~5일이고, 비용은 10~20만 원입니다.",
        "기간은 3~5일이고, 비용은 10~20만 원입니다.",
    ),
    (
        r"**최대 50%**까지 할인되고 \(x \ne 1\)입니다.",
        "**최대 50%**까지 할인되고 x ≠ 1입니다.",
    ),
    (
        "범위는 $5~$10이고 **주의:**다음",
        "범위는 $5~$10이고 **주의:**다음",
    ),
];

const LADDER_SEQUENCES: &[Case] = &[
    (r"(a_1,a_2,\dots,a_n)", "(a₁,a₂,…,aₙ)"),
    (r"(\binom n2)", "(C(n, 2))"),
    (r"(\dfrac{1}{2})", "(1/2)"),
    ("[\nC:\\alpha\\beta\n]", "[\nC:\\alpha\\beta\n]"),
];

const SINGLE_ANSWERS: &[Case] = &[
    (
        "선택지가 5개라면\n[\n\\frac{5\\cdot4}{2}=10\n]\n개입니다. 또한 (\\frac{n(n-1)}{2})입니다.",
        "선택지가 5개라면\n\n(5 · 4)/2 = 10\n\n개입니다. 또한 ((n(n - 1))/2)입니다.",
    ),
    (
        "[\n\\boxed{\\binom n2=\\frac{n(n-1)}2}\n]",
        "\n\\[C(n, 2) = (n(n - 1))/2\\]\n",
    ),
    (
        r"가격은 $5부터 $10까지입니다. 수식: $\frac{5}{2}$",
        "가격은 $5부터 $10까지입니다. 수식: 5/2",
    ),
    ("# 제목\n**계산**: $\\frac{5}{2}$", "# 제목\n**계산**: 5/2"),
];

const MARKDOWN_PREFIX: &str = "# 제목\n**강조**와 [링크](https://example.com)\n- 항목\n> 인용\n";

const CODE_SUFFIX: &str =
    "\n```tex\n\\[\\frac{5}{2}\\]\n```\n`$\\frac{5}{2}$`\n````\n```tex\n$\\pi$\n```\n````";

#[test]
fn answer_regressions_render_readably() {
    assert_renders(render_math_markdown, ANSWER_REGRESSIONS);
}

#[test]
fn dollar_prose_stays_literal() {
    assert_renders(render_math_markdown, DOLLAR_PROSE);
}

#[test]
fn unclosed_delimiter_keeps_following_text() {
    assert_renders(render_math_markdown, UNCLOSED_DELIMITERS);
}

#[test]
fn repeated_unclosed_delimiters_stay_unchanged_in_bounded_time() {
    for (unit, count) in [
        (r"\(a ", 100_000),
        (r"\begin{x}", 50_000),
        ("[\n", 100_000),
        ("$5 ", 100_000),
    ] {
        let input = unit.repeat(count);
        let got = render_within(render_math_markdown, input.clone(), BOUND);
        assert!(
            got.as_deref() == Some(input.as_str()),
            "repeated {unit:?} changed or exceeded {BOUND:?}"
        );
    }
}

#[test]
fn korean_markdown_stays_literal() {
    assert_renders(render_math_markdown, KOREAN_MARKDOWN);
}

#[test]
fn ladder_sequences_and_loose_commands() {
    assert_renders(render_math_markdown, LADDER_SEQUENCES);
}

#[test]
fn single_answers_render_readably() {
    assert_renders(render_math_markdown, SINGLE_ANSWERS);
}

#[test]
fn markdown_and_code_surround_rendered_math() {
    let input = format!(
        "{MARKDOWN_PREFIX}{}{CODE_SUFFIX}",
        r"\(\frac{5\cdot4}{2}=10\)"
    );
    let want = format!("{MARKDOWN_PREFIX}(5 · 4)/2 = 10{CODE_SUFFIX}");
    assert_renders(render_math_markdown, &[(&input, &want)]);
}
