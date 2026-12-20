#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use chatbot_platform::plaintext::fold_eq_ascii;
use chatbot_platform::weburl::{self, Authority};
use regex::Regex;
use url::{Url, form_urlencoded};

use super::preset::selected_message;
use super::wire::OutputItem;
use chatbot_provider::ai::Citation;
use chatbot_provider::websearch::normalize_sources;

const URL_CITATION: &str = "url_citation";
const OUTPUT_TEXT: &str = "output_text";
const TRACKING_KEY: &str = "utm_source";
const TRACKING_VALUE: &str = "openai";

static HTTPS_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https://[^\t\n\f\r <>"\])]+"#).expect("https url pattern"));

pub fn extract(output: &[&OutputItem], selected_text: &str) -> Vec<Citation> {
    let Some(item) = selected_message(output, selected_text) else {
        return Vec::new();
    };
    let sources: Vec<Citation> = item
        .parts()
        .filter(|part| part.kind.as_str() == OUTPUT_TEXT)
        .flat_map(|part| part.annotations.objects())
        .filter(|annotation| annotation.kind.as_str() == URL_CITATION)
        .map(|annotation| Citation {
            title: annotation.title.as_str().to_owned(),
            url: strip_tracking_param(annotation.url.as_str()),
        })
        .collect();
    normalize_sources(&sources)
}

pub fn strip_tracking_params(text: &str) -> String {
    HTTPS_URL
        .replace_all(text, |captures: &regex::Captures<'_>| {
            strip_tracking_param(&captures[0])
        })
        .into_owned()
}

pub fn strip_tracking_param(raw: &str) -> String {
    let Some((query_start, query_end)) = tracked_query(raw) else {
        return raw.to_owned();
    };
    let query = &raw[query_start + 1..query_end];
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| !is_tracking_pair(pair))
        .collect();
    if kept.len() == query.split('&').count() {
        return raw.to_owned();
    }
    if kept.is_empty() {
        return format!("{}{}", &raw[..query_start], &raw[query_end..]);
    }
    format!(
        "{}{}{}",
        &raw[..=query_start],
        kept.join("&"),
        &raw[query_end..]
    )
}

fn tracked_query(raw: &str) -> Option<(usize, usize)> {
    let reference = raw.split_once('#').map_or(raw, |(reference, _)| reference);
    if reference.starts_with(' ')
        || reference.contains(|character: char| character.is_ascii_control())
    {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    let has_host = Authority::of(raw).is_some_and(|authority| !authority.host.is_empty());
    if parsed.scheme() != "https" || !has_host || !weburl::components_decodable(&parsed) {
        return None;
    }
    let (_, raw_query) = reference.split_once('?')?;
    if raw_query.is_empty() {
        return None;
    }
    let query_start = raw.find('?')?;
    let query_end = raw[query_start + 1..]
        .find('#')
        .map_or(raw.len(), |offset| query_start + 1 + offset);
    Some((query_start, query_end))
}

fn is_tracking_pair(pair: &str) -> bool {
    if !pair.contains('=') {
        return false;
    }
    form_urlencoded::parse(pair.as_bytes())
        .next()
        .is_some_and(|(key, value)| {
            key == TRACKING_KEY && fold_eq_ascii(value.trim(), TRACKING_VALUE)
        })
}
