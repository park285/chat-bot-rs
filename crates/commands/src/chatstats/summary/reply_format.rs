pub(super) const REPLY_HEADING: &str = "✅ 채팅 ";

pub(super) const SEPARATOR: &str = "════════════════════";

pub fn render_summary_reply(count: usize, summary: &str) -> String {
    format!(
        "{REPLY_HEADING}{count}건의 요약 완료\n\n{SEPARATOR}\n\n\n{}\n\n{SEPARATOR}",
        summary.trim()
    )
}
