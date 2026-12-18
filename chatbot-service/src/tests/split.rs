use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use crate::split::{MAX_REPLY_PART_CHARS, split_reply_text, split_reply_text_within};

fn within(text: &str, limit: usize) -> Vec<String> {
    split_reply_text_within(text, NonZeroUsize::new(limit).expect("positive limit"))
}

fn length(part: &str) -> usize {
    part.chars().count()
}

fn visible(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn keeps_order(original: &str, parts: &[String]) -> bool {
    let mut produced = visible(&parts.concat())
        .chars()
        .collect::<Vec<_>>()
        .into_iter();
    visible(original)
        .chars()
        .all(|wanted| produced.by_ref().any(|character| character == wanted))
}

fn assert_well_formed(text: &str, limit: usize, parts: &[String]) {
    if parts.len() == 1 && parts[0] == text {
        return;
    }
    for part in parts {
        assert!(length(part) <= limit, "part over {limit}: {part:?}");
        assert!(
            !part.starts_with(['\r', '\n']),
            "part starts with a line break: {part:?}"
        );
        assert!(!part.trim().is_empty(), "blank part: {part:?}");
    }
    assert!(
        keeps_order(text, parts),
        "content lost for {text:?}: {parts:?}"
    );
}

#[test]
fn short_text_stays_whole() {
    assert_eq!(within("짧은 답변", 100), vec!["짧은 답변".to_owned()]);
    let exact = "가".repeat(100);
    assert_eq!(within(&exact, 100), vec![exact.clone()]);
    assert_eq!(split_reply_text("답변"), vec!["답변".to_owned()]);
}

#[test]
fn packs_lines_within_limit() {
    let paragraph = "가".repeat(30);
    let text = [
        paragraph.as_str(),
        &paragraph,
        "",
        &paragraph,
        &paragraph,
        &paragraph,
    ]
    .join("\n");
    let parts = within(&text, 70);
    assert!(parts.len() >= 2);
    assert_well_formed(&text, 70, &parts);
    assert_eq!(parts.join("\n").replace('\n', ""), text.replace('\n', ""));
}

#[test]
fn reopens_code_fence_across_parts() {
    let mut lines = vec!["설명".to_owned(), "\u{60}\u{60}\u{60}python".to_owned()];
    lines.extend(std::iter::repeat_n("print('hello world')".to_owned(), 12));
    lines.extend(["\u{60}\u{60}\u{60}".to_owned(), "끝".to_owned()]);
    let text = lines.join("\n");
    let parts = within(&text, 80);
    assert!(parts.len() >= 3);
    assert_well_formed(&text, 80, &parts);
    let fence = "\u{60}\u{60}\u{60}";
    for part in &parts[1..parts.len() - 1] {
        assert!(part.starts_with(&format!("{fence}python\n")), "{part:?}");
        assert!(part.ends_with(&format!("\n{fence}")), "{part:?}");
    }
    assert!(parts.last().is_some_and(|part| part.ends_with("끝")));
}

#[test]
fn bounds_overlong_fence_lines() {
    let marker = "\u{60}".repeat(40);
    let text = format!("{marker}\n{}\n{marker}", "코드 ".repeat(30));
    let parts = within(&text, 30);
    assert_well_formed(&text, 30, &parts);
}

#[test]
fn hard_splits_an_overlong_line() {
    let parts = within(&"가".repeat(250), 100);
    assert_eq!(
        parts.iter().map(|part| length(part)).collect::<Vec<_>>(),
        [100, 100, 50]
    );
}

#[test]
fn fence_opening_at_part_end_moves_to_next_part() {
    let text = "xxxxxxxx\n~~~\nbody\n~~~";
    let parts = within(text, 12);
    assert_eq!(parts, ["xxxxxxxx", "~~~\nbody\n~~~"]);
    assert_well_formed(text, 12, &parts);
}

#[test]
fn final_fence_line_is_kept() {
    let parts = within(
        "bb cc\nxxxxxx\nbb cc\nxxxxxxxxxx\nbb cc\n\u{60}\u{60}\u{60}py",
        12,
    );
    assert_eq!(
        parts.last().map(String::as_str),
        Some("bb cc\n\u{60}\u{60}\u{60}py")
    );
}

struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).expect("bound fits"))
            .expect("index fits")
    }

    fn pick<'a>(&mut self, options: &[&'a str]) -> &'a str {
        options[self.below(options.len())]
    }

    fn text(&mut self) -> String {
        const TOKENS: [&str; 16] = [
            "가",
            "나다라",
            "😀",
            "👍🏽",
            "a",
            "hello ",
            " ",
            "\t",
            "\u{60}\u{60}\u{60}",
            "\u{60}\u{60}\u{60}python",
            "~~~",
            "\u{60}\u{60}\u{60}\u{60}",
            "\u{60}",
            "é",
            "\r",
            "xxxxxxxxxxxxxxxx",
        ];
        let lines = 1 + self.below(30);
        let separator = if self.below(5) == 0 { "\r\n" } else { "\n" };
        (0..lines)
            .map(|_| {
                let tokens = self.below(8);
                (0..tokens).map(|_| self.pick(&TOKENS)).collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(separator)
    }
}

#[test]
fn generated_replies_stay_within_limit_and_keep_content() {
    let mut generator = Generator(0x9e37_79b9_7f4a_7c15);
    let limits = [1, 2, 3, 8, 12, 13, 16, 20, 31, 64, 100];
    for _ in 0..3000 {
        let text = generator.text();
        let limit = limits[generator.below(limits.len())];
        let parts = within(&text, limit);
        assert_well_formed(&text, limit, &parts);
    }
}

struct Markdown(Generator);

impl Markdown {
    fn prose(&mut self) -> String {
        const WORDS: [&str; 8] = [
            "가나다",
            "hello",
            "😀",
            "값을",
            "계산합니다",
            "a",
            "é",
            "12345",
        ];
        let words = 1 + self.0.below(40);
        let line = (0..words)
            .map(|_| self.0.pick(&WORDS))
            .collect::<Vec<_>>()
            .join(" ");
        if self.0.below(10) == 0 {
            line.repeat(1 + self.0.below(20))
        } else {
            line
        }
    }

    fn fenced(&mut self) -> String {
        let marker = self
            .0
            .pick(&["\u{60}\u{60}\u{60}", "~~~", "\u{60}\u{60}\u{60}\u{60}"]);
        let info = self.0.pick(&["", "py", "rust"]);
        let lines = 1 + self.0.below(12);
        let body: Vec<String> = (0..lines)
            .map(|_| format!("    {}", self.prose()))
            .collect();
        format!("{marker}{info}\n{}\n{marker}", body.join("\n"))
    }

    fn document(&mut self) -> String {
        let blocks = 1 + self.0.below(12);
        (0..blocks)
            .map(|_| {
                if self.0.below(3) == 0 {
                    self.fenced()
                } else {
                    self.prose()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn fence_run(line: &str) -> &str {
    let trimmed = line.trim();
    ['\u{60}', '~']
        .iter()
        .map(|&fence| trimmed.len() - trimmed.trim_start_matches(fence).len())
        .find(|&run| run >= 3)
        .map_or("", |run| &trimmed[..run])
}

fn fences_balanced(part: &str, limit: usize) -> bool {
    let mut open: Option<&str> = None;
    for line in part.lines() {
        let marker = fence_run(line);
        let trimmed = line.trim();
        open = match open {
            _ if marker.is_empty() => open,
            None if marker.len() > limit / 4 => None,
            None => Some(marker),
            Some(current)
                if trimmed.starts_with(current)
                    && trimmed
                        .chars()
                        .all(|character| current.starts_with(character)) =>
            {
                None
            }
            Some(current) => Some(current),
        };
    }
    open.is_none()
}

#[test]
fn well_formed_markdown_parts_keep_balanced_fences() {
    let mut markdown = Markdown(Generator(0x2545_f491_4f6c_dd1d));
    let limits = [16, 20, 31, 48, 64, 100, 200];
    for _ in 0..2000 {
        let text = markdown.document();
        let limit = limits[markdown.0.below(limits.len())];
        let parts = within(&text, limit);
        assert_well_formed(&text, limit, &parts);
        if parts.len() > 1 {
            for part in &parts {
                assert!(
                    fences_balanced(part, limit),
                    "unbalanced part at {limit}: {part:?}"
                );
            }
        }
    }
}

fn assert_quick(budget: Duration, work: impl FnOnce() -> Vec<String>) -> Vec<String> {
    let started = Instant::now();
    let parts = work();
    assert!(
        started.elapsed() < budget,
        "split took {:?}",
        started.elapsed()
    );
    parts
}

#[test]
fn worst_case_inputs_finish_within_budget() {
    let single_line = "가".repeat(4 << 20);
    let parts = assert_quick(Duration::from_secs(10), || split_reply_text(&single_line));
    assert_eq!(
        parts.len(),
        (4_usize << 20).div_ceil(MAX_REPLY_PART_CHARS.get())
    );
    let fences = "\u{60}\u{60}\u{60}\nx\n".repeat(400_000);
    let parts = assert_quick(Duration::from_secs(10), || split_reply_text(&fences));
    assert!(
        parts
            .iter()
            .all(|part| length(part) <= MAX_REPLY_PART_CHARS.get())
    );
    let long_lines = format!("~~~\n{}", format!("{}\n", "a".repeat(9_000)).repeat(200));
    let parts = assert_quick(Duration::from_secs(10), || within(&long_lines, 100));
    assert!(parts.iter().all(|part| length(part) <= 100));
}
