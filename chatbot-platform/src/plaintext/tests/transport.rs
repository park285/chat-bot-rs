use super::{Case, assert_renders, assert_unchanged, transported};
use crate::plaintext::{render_math_markdown, render_plain_after_mention};

const NATIVE_RICH_TEXT: &[&str] = &[
    "# 제목\n- **강조**\n> 인용",
    "**'응급환자 이송(구급차)'**과 **'국가 원수 경호 및 안보(대통령 탑승)'**라는 목적",
    "***굵은 기울임***과 ~~취소선~~, ||스포일러||",
    "| 이름 | 값 |\n| --- | --- |\n| `a|b` | **강조** |",
    "```tex\n$\\frac12$\n```\n`$\\pi$`",
    "[**링크**](https://example.com/a_(b))\n\n[참조][id]\n\n[id]: /$x^2$/file",
    "원래\u{200b}문자와 결합 문자 x\u{336}",
];

const READABLE_SOURCE: &str = "# 제목\n- **강조**\n> 인용\n\n[출처](https://example.com/source)";

const LOOSE_LATEX: &str = "즉,\n[\n\\pi=\\frac{a}{b}\\quad(a,b\\in \\mathbb{Z},\\ b>0)\n]\n또한 (\\sin x>0)이고 (n\\in\\mathbb{N})입니다.";

const LOOSE_NON_LATEX: &str = "일반 괄호 (hello_world) 와\n[\nnot_math_block\n]";

const WINDOWS_PATHS: &str = "경로 (C:\\temp\\foo) 와\n[\nC:\\Users\\kapu\\notes.txt\n]";

const MENTION_BODY: &str = "**답변 본문**";

const FOLLOWUP_TRANSPORT: &[Case] = &[
    (
        "\\[\n\\begin{aligned}\n1+1\n&=1+S(0)\\\\\n&=S(1+0)\\\\\n&=S(1)\\\\\n&=2\n\\end{aligned}\n\\]",
        "┌─ aligned ─────\n\n│ 1 + 1 = 1 + S(0)\n│ = S(1 + 0)\n│ = S(1)\n│ = 2\n└────────────",
    ),
    (
        "$\\begin{pmatrix}1&2% & bogus\n\\\\3&4\\end{pmatrix}$",
        "( (1, 2); (3, 4) )",
    ),
    (
        r"\begin{align}a&=b\\*[2pt]c&=d\end{align}",
        "┌─ align ─────\n\n│ a = b\n│ c = d\n└────────────",
    ),
    (
        r"\begin{cases}1&x>0\\0&\text{그 외}\end{cases}",
        "┌─ cases ─────\n\n│ 1 if x > 0\n│ 0 그 외\n└────────────",
    ),
    (
        r"$\sin{x}+\log_{2}{8}+\operatorname{rank}A$",
        "sin x + log₂ 8 + rank A",
    ),
    (
        r"\begin{equation*}\begin{split}a&=b\\&=c\end{split}\end{equation*}",
        "┌─ split ─────\n\n│ a = b\n│ = c\n└────────────",
    ),
    (
        r"$\begin{vmatrix}1&2\\3&4\end{vmatrix}$",
        "| (1, 2); (3, 4) |",
    ),
    (r"$\left\langle\rho,\psi\right\rangle$", "⟨ρ,ψ⟩"),
    (
        r"\[\begin{align}a&=b\\[bad]c&=d\end{align}\]",
        r"\[\begin{align}a&=b\\[bad]c&=d\end{align}\]",
    ),
    (
        r"$\begin{array}{c|c}1&2\end{array}$",
        r"$\begin{array}{c|c}1&2\end{array}$",
    ),
];

const CODE_MATH: &[&str] = &["```tex\n$\\sin{x}$\n```", r"`$\sin{x}$`"];

fn assert_contains(got: &str, wanted: &[&str], banned: &[&str]) {
    let missing: Vec<&&str> = wanted.iter().filter(|part| !got.contains(**part)).collect();
    let present: Vec<&&str> = banned.iter().filter(|part| got.contains(**part)).collect();
    assert!(
        missing.is_empty() && present.is_empty(),
        "got={got:?} missing={missing:?} present={present:?}"
    );
}

#[test]
fn native_rich_text_source_is_unchanged() {
    assert_unchanged(render_math_markdown, NATIVE_RICH_TEXT);
}

#[test]
fn plain_render_keeps_readable_content_and_link_destinations() {
    assert_contains(
        &render_plain_after_mention(READABLE_SOURCE, "alice"),
        &["제목", "강조", "인용", "출처", "https://example.com/source"],
        &["# 제목", "**강조**", "[출처]("],
    );
}

#[test]
fn loose_bracket_and_inline_latex_render() {
    assert_contains(
        &render_math_markdown(LOOSE_LATEX),
        &["π", "ℤ", "sin x > 0", "n ∈ ℕ"],
        &[r"\frac", r"\mathbb", r"\sin"],
    );
}

#[test]
fn loose_non_latex_and_windows_paths_stay_literal() {
    assert_contains(
        &render_math_markdown(LOOSE_NON_LATEX),
        &["(hello_world)", "[\nnot_math_block\n]"],
        &[],
    );
    assert_contains(
        &render_math_markdown(WINDOWS_PATHS),
        &[r"(C:\temp\foo)", "[\nC:\\Users\\kapu\\notes.txt\n]"],
        &[],
    );
}

#[test]
fn mention_line_stays_literal() {
    let body = kakaoformat::render(MENTION_BODY);
    for (mention, nickname) in [(r"@경로\(원문\)", r"경로\(원문\)"), ("@_별칭_", "_별칭_")]
    {
        let input = format!("{mention}\n\n{MENTION_BODY}");
        assert_eq!(
            render_plain_after_mention(&input, nickname),
            format!("{mention}\n\n{body}")
        );
    }
    assert_eq!(render_plain_after_mention(MENTION_BODY, "alice"), body);
}

#[test]
fn followup_math_survives_transport() {
    assert_renders(transported, FOLLOWUP_TRANSPORT);
}

#[test]
fn math_in_code_stays_literal_through_transport() {
    for input in CODE_MATH {
        let got = transported(input);
        assert!(got.contains(r"$\sin{x}$"), "input={input:?} got={got:?}");
    }
}
