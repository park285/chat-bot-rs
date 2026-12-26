use std::borrow::Cow;
use std::sync::LazyLock;

use chatbot_platform::plaintext;
use regex::Regex;

pub const COMPACT_CASUAL_REPLY: &str = "대기 중입니다. 궁금한 게 있으면 말씀해 주세요.";
pub const MAX_CASUAL_PROMPT_BYTES: usize = 1024;

const CASUAL_PROMPT_TOKENS: [&str; 16] = [
    "뭐해",
    "뭐함",
    "뭐하니",
    "뭐하세요",
    "뭐하고있어",
    "뭐하고있어요",
    "안녕",
    "하이",
    "ㅎㅇ",
    "반가워",
    "고마워",
    "감사해",
    "잘자",
    "잘가",
    "굿모닝",
    "굿밤",
];

const CHROME_LINES: [&str; 6] = [
    "[웹 검색 적용]",
    "[검색 결과 없음]",
    "[검색 오류]",
    "[web search used]",
    "[no search results]",
    "[search error]",
];

const SECTION_TITLES: [&str; 2] = ["검증된 출처", "verified sources"];

const SERVICE_PROMPTS: [&str; 4] = [
    "도와드릴 준비가 되어 있습니다",
    "무엇을 도와드릴까요",
    "궁금하신 내용이나 처리하고 싶은 일이 있으시면 말씀해 주세요",
    "궁금하신 내용이 있으시면 말씀해 주세요",
];

static NOT_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").expect("casual token pattern compiles"));

static HONORIFICS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("고객님께서|고객님께|고객님을|고객님은|고객님,|고객님|사용자님")
        .expect("honorific pattern compiles")
});

pub fn is_casual_prompt(prompt: &str) -> bool {
    if prompt.len() > MAX_CASUAL_PROMPT_BYTES {
        return false;
    }
    let normalized = normalize_token(prompt);
    !normalized.is_empty() && CASUAL_PROMPT_TOKENS.contains(&normalized.as_str())
}

pub fn normalize_token(raw: &str) -> String {
    let lowered = plaintext::lower(raw.trim());
    match NOT_TOKEN.replace_all(&lowered, "") {
        Cow::Borrowed(_) => lowered,
        Cow::Owned(normalized) => normalized,
    }
}

pub fn compact_casual_text(raw: &str) -> String {
    let mut cleaned = String::new();
    for line in raw.trim().lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("[KST ") {
            continue;
        }
        let lowered = plaintext::lower(trimmed);
        if CHROME_LINES.contains(&lowered.as_str()) {
            continue;
        }
        if SECTION_TITLES.contains(&lowered.as_str()) {
            break;
        }
        if !cleaned.is_empty() {
            cleaned.push('\n');
        }
        let stripped = HONORIFICS.replace_all(trimmed, "");
        let mut words = stripped.split_whitespace();
        if let Some(first) = words.next() {
            cleaned.push_str(first);
            for word in words {
                cleaned.push(' ');
                cleaned.push_str(word);
            }
        }
    }
    cleaned.truncate(cleaned.trim_end().len());
    if cleaned.is_empty()
        || SERVICE_PROMPTS
            .iter()
            .any(|phrase| cleaned.contains(phrase))
    {
        return COMPACT_CASUAL_REPLY.to_owned();
    }
    cleaned
}
