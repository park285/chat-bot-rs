use std::fmt::Write as _;
use std::time::Duration;

use super::catalog::{CatalogSummary, CategorySummary, KeySummary};

const COMMAND_PREFIX: &str = "!";
const MAX_UNKNOWN_QUERY_CHARS: usize = 24;
const SEE_MORE_PADDING: usize = 500;
const SEE_MORE_HEAD_MAX_LINES: usize = 4;
const ZERO_WIDTH_SPACE: &str = "\u{200b}";

pub fn sanitize_query(query: &str) -> String {
    let cleaned = query.split_whitespace().collect::<Vec<_>>().join(" ");
    match cleaned.char_indices().nth(MAX_UNKNOWN_QUERY_CHARS) {
        Some((end, _)) => format!("{}...", &cleaned[..end]),
        None => cleaned,
    }
}

pub fn format_catalog(summary: &CatalogSummary, rate_limit: usize) -> String {
    let command = &summary.command;
    let mut text = format!(
        "[{command} 목록] 총 {}장 · {}개 키\n- 랜덤 발송: {COMMAND_PREFIX}{command} / {COMMAND_PREFIX}{command} <카테고리|키>\n- 카테고리별 보기: {COMMAND_PREFIX}{command} <카테고리> 목록\n- 발송 제한: 인당 1분 최대 {rate_limit}장\n\n카테고리: {}",
        summary.total_count,
        summary.key_count,
        category_inline_list(&summary.categories),
    );
    for category in &summary.categories {
        let _ = write!(
            text,
            "\n\n[{}] ({}장)\n{}",
            category_heading(category),
            category.image_count,
            key_inline_list(&category.keys),
        );
    }
    fold_for_see_more(&text)
}

pub fn format_category(category: &CategorySummary) -> String {
    let command = &category.command;
    format!(
        "[{command} · {}] {}장\n- 랜덤 발송: {COMMAND_PREFIX}{command} {}\n- 전체 목록: {COMMAND_PREFIX}{command} 목록\n\n키: {}",
        category_heading(category),
        category.image_count,
        category.name,
        key_inline_list(&category.keys),
    )
}

pub fn format_unknown(summary: Option<&CatalogSummary>, query: &str) -> String {
    let query = sanitize_query(query);
    summary.map_or_else(
        || format!("등록되지 않은 키입니다: '{query}'"),
        |summary| {
            format_unknown_with_inline(
                &summary.command,
                &category_inline_list(&summary.categories),
                &query,
            )
        },
    )
}

pub(super) fn format_unknown_with_inline(
    command: &str,
    categories_inline: &str,
    sanitized_query: &str,
) -> String {
    format!(
        "등록되지 않은 {command} 키입니다: '{sanitized_query}'\n카테고리: {categories_inline}\n전체 목록은 {COMMAND_PREFIX}{command} 목록으로 확인해주세요."
    )
}

pub fn format_rate_limited(command: &str, limit: usize, retry_after: Duration) -> String {
    let seconds = retry_after.as_nanos().div_ceil(1_000_000_000).max(1);
    format!("{command}은 1분에 {limit}장까지 보낼 수 있습니다. {seconds}초 후 다시 시도해주세요.")
}

fn category_heading(category: &CategorySummary) -> String {
    if category.aliases.is_empty() {
        category.name.clone()
    } else {
        format!("{} · {}", category.name, category.aliases.join(", "))
    }
}

pub(super) fn category_inline_list(categories: &[CategorySummary]) -> String {
    categories
        .iter()
        .map(|category| {
            let mut label = category.name.clone();
            for alias in &category.aliases {
                label.push('/');
                label.push_str(alias);
            }
            format!("{label}({})", category.image_count)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn key_inline_list(keys: &[KeySummary]) -> String {
    keys.iter()
        .map(|key| {
            if key.count > 1 {
                format!("{}({})", key.key, key.count)
            } else {
                key.key.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn fold_for_see_more(text: &str) -> String {
    if text.contains("\u{200b}\u{200b}") {
        return text.to_owned();
    }
    let Some((head, rest)) = see_more_head(text) else {
        return text.to_owned();
    };
    if rest.trim().is_empty() {
        return text.to_owned();
    }
    let mut folded =
        String::with_capacity(text.len() + SEE_MORE_PADDING * ZERO_WIDTH_SPACE.len() + 1);
    folded.push_str(head);
    folded.push_str(&ZERO_WIDTH_SPACE.repeat(SEE_MORE_PADDING));
    folded.push('\n');
    folded.push_str(rest);
    folded
}

fn see_more_head(text: &str) -> Option<(&str, &str)> {
    let (first, after_first) = text.split_once('\n')?;
    let mut head_len = first.len();
    let mut next = after_first;
    for _ in 0..SEE_MORE_HEAD_MAX_LINES {
        let (line, remaining) = next.split_once('\n').unwrap_or((next, ""));
        if line.trim().is_empty() {
            return Some((&text[..head_len], next));
        }
        if !next.contains('\n') {
            break;
        }
        head_len += 1 + line.len();
        next = remaining;
    }
    Some((first, after_first))
}
