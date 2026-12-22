use std::sync::LazyLock;

use chatbot_guard::outputguard::Restricted;
use chatbot_session::prompt::GenerationProtection;
use regex::Regex;

pub const CORRECTION_INSTRUCTION: &str = "이전 출력은 미래 행동 약속뿐이어서 사용할 수 없습니다. 제공된 컨텍스트만 사용해 지금 이 응답 안에서 완결된 답변을 작성하세요. 검색 도구를 호출하거나 나중에 확인하겠다고 약속하지 마세요.";

pub const MAX_PROMISE_CHARS: usize = 180;
pub const MAX_PROMISE_SCAN_BYTES: usize = 64 * 1024;

static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        r"(?i)^[\t\n\f\r ]*(?:관련[\t\n\f\r ]*)?(?:출처를[\t\n\f\r ]*)?(?:먼저[\t\n\f\r ]*)?(?:찾아|검색|확인)(?:해|하여)?[\t\n\f\r ]*(?:볼게요|보겠습니다|하겠습니다|할게요|드리겠습니다)[.!…\t\n\f\r ]*$",
        r"(?i)^[\t\n\f\r ]*(?:제가[\t\n\f\r ]*)?(?:먼저[\t\n\f\r ]*)?(?:찾아|검색|확인)[\t\n\f\r ]*보도록[\t\n\f\r ]*하겠습니다[.!…\t\n\f\r ]*$",
        r"(?i)^[\t\n\f\r ]*(?:i(?:'|’)ll|i will|let me)[\t\n\f\r ]+(?:look it up|search|check|verify)(?:[\t\n\f\r ]+(?:first|for you))?[.!…\t\n\f\r ]*$",
    ]
    .map(|pattern| Regex::new(pattern).expect("promise pattern compiles"))
});

pub(super) fn is_promise_body(raw: &str, parsed_body: Option<&str>) -> bool {
    if raw.len() > MAX_PROMISE_SCAN_BYTES {
        return false;
    }
    let trimmed = raw.trim();
    let text = match parsed_body {
        Some(body) if !body.trim().is_empty() => body.trim(),
        _ => trimmed,
    };
    !text.is_empty()
        && text.chars().count() <= MAX_PROMISE_CHARS
        && !text.contains("\n\n")
        && PATTERNS.iter().any(|pattern| pattern.is_match(text))
}

pub(super) fn validate_parts(
    protection: &GenerationProtection,
    raw: &str,
    answer_body: Option<&str>,
    artifact_content: Option<&str>,
) -> Result<(), Restricted> {
    let body = answer_body.unwrap_or_default();
    if body.trim().is_empty() {
        return protection.validate(raw);
    }
    protection.validate(body)?;
    match artifact_content {
        Some(content) if !content.trim().is_empty() => protection.validate(content),
        _ => Ok(()),
    }
}
