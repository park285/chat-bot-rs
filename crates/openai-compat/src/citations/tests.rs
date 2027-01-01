use super::{extract, strip_tracking_param, strip_tracking_params};
use crate::preset::select_completion;
use chatbot_provider::websearch::{MAX_SOURCE_TITLE_BYTES, MAX_SOURCE_URL_BYTES, MAX_SOURCES};
use llm::openai::wire::OutputItem;

#[test]
fn tracking_parameters_are_removed_from_https_links() {
    for (text, expected) in [
        (
            "see https://example.com/a?utm_source=openai now",
            "see https://example.com/a now",
        ),
        (
            "https://example.com/a?utm_source=openai&k=v",
            "https://example.com/a?k=v",
        ),
        (
            "https://example.com/a?k=v&utm_source=OpenAI",
            "https://example.com/a?k=v",
        ),
        (
            "http://example.com/a?utm_source=openai",
            "http://example.com/a?utm_source=openai",
        ),
        (
            "https://example.com/a?utm_source=other",
            "https://example.com/a?utm_source=other",
        ),
        (
            "(https://example.com/a?utm_source=openai)",
            "(https://example.com/a)",
        ),
    ] {
        assert_eq!(strip_tracking_params(text), expected, "{text}");
    }
}

#[test]
fn url_citations_become_sources() {
    let output: Vec<OutputItem> = serde_json::from_str(r#"[{"type":"message","status":"completed","content":[{"type":"output_text","text":"answer","annotations":[
        {"type":"url_citation","title":" Doc ","url":"https://example.com/a?utm_source=openai"},
        {"type":"file_citation","title":"f"},
        {"type":"url_citation","title":"bad","url":"not a url"}
    ]}]}]"#)
    .expect("output");
    let refs: Vec<&OutputItem> = output.iter().collect();
    let citations = extract(select_completion(&refs).message);
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0].url, "https://example.com/a");
}

fn message(phase: &str, text: &str, annotations: &[String]) -> String {
    format!(
        r#"{{"type":"message","status":"completed","phase":"{phase}","content":[{{"type":"output_text","text":"{text}","annotations":[{}]}}]}}"#,
        annotations.join(",")
    )
}

fn citation(title: &str, url: &str) -> String {
    format!(r#"{{"type":"url_citation","title":"{title}","url":"{url}"}}"#)
}

fn sources(items: &[String], selected: &str) -> Vec<(String, String)> {
    let output: Vec<OutputItem> =
        serde_json::from_str(&format!("[{}]", items.join(","))).expect("output");
    let refs: Vec<&OutputItem> = output.iter().collect();
    let selection = select_completion(&refs);
    assert_eq!(selection.text, selected);
    extract(selection.message)
        .into_iter()
        .map(|citation| (citation.title, citation.url))
        .collect()
}

#[test]
fn citations_apply_shared_source_rules() {
    let mut annotations = vec![
        citation("", "https://10.0.0.1/private"),
        citation("", "https://192.0.2.1/documentation"),
        citation("", "https://user@example.com/credential"),
        citation(
            "",
            &format!("https://example.com/{}", "x".repeat(MAX_SOURCE_URL_BYTES)),
        ),
        r#"{"type":"file_citation","url":"https://example.com/file"}"#.to_owned(),
    ];
    annotations.extend((0..MAX_SOURCES + 2).map(|index| {
        citation(
            &format!("Source {index}"),
            &format!("https://example.com/{index}"),
        )
    }));
    let urls: Vec<String> = sources(&[message("final_answer", "final", &annotations)], "final")
        .into_iter()
        .map(|(_, url)| url)
        .collect();
    let expected: Vec<String> = (0..MAX_SOURCES)
        .map(|index| format!("https://example.com/{index}"))
        .collect();
    assert_eq!(urls, expected);
}

#[test]
fn citation_titles_use_shared_limit() {
    let within = "a".repeat(MAX_SOURCE_TITLE_BYTES);
    let over = format!("{within}a");
    let annotations = [
        citation(&within, "https://example.com/within"),
        citation(&over, "https://www.example.org/over"),
    ];
    let titles: Vec<String> = sources(&[message("final_answer", "final", &annotations)], "final")
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    assert_eq!(titles, [within, "example.org".to_owned()]);
}

#[test]
fn citations_come_only_from_selected_final_message() {
    let items = [
        message(
            "commentary",
            "commentary",
            &[citation("Commentary", "https://example.com/commentary")],
        ),
        message(
            "final_answer",
            "final",
            &[citation(
                "Official documentation",
                "https://example.com/doc?utm_source=openai&topic=go",
            )],
        ),
    ];
    assert_eq!(
        sources(&items, "final"),
        [(
            "Official documentation".to_owned(),
            "https://example.com/doc?topic=go".to_owned()
        )]
    );
}

#[test]
fn identical_text_keeps_only_the_winning_messages_citations() {
    let items = [
        message(
            "commentary",
            "same",
            &[citation("Draft", "https://example.com/draft")],
        ),
        message(
            "final_answer",
            " same ",
            &[citation("First", "https://example.com/first")],
        ),
        message(
            "final_answer",
            "same",
            &[citation("Later", "https://example.com/later")],
        ),
    ];
    assert_eq!(
        sources(&items, "same"),
        [("First".to_owned(), "https://example.com/first".to_owned())]
    );
}

#[test]
fn tracking_strip_preserves_other_url_state() {
    for (text, expected) in [
        (
            "source ([doc](https://example.com/path?utm_source=openai&topic=go#section)) and https://example.org/?utm_source=partner",
            "source ([doc](https://example.com/path?topic=go#section)) and https://example.org/?utm_source=partner",
        ),
        (
            "https://example.com/?utm_source=OpenAI&utm_source=partner",
            "https://example.com/?utm_source=partner",
        ),
        (
            "https://example.com/?z=%2F&utm_source=openai&a=hello+world&z=two",
            "https://example.com/?z=%2F&a=hello+world&z=two",
        ),
    ] {
        assert_eq!(strip_tracking_params(text), expected);
    }
}

#[test]
fn tracking_gate_follows_url_parse_rules() {
    for (raw, expected) in [
        (
            "https://x.example/a?utm_source=openai#frag ",
            "https://x.example/a#frag ",
        ),
        (
            "https://x.example/a?utm_source=openai#t\u{1}",
            "https://x.example/a#t\u{1}",
        ),
        (
            "https://x.example/a?k=%zz&utm_source=OpenAI%20",
            "https://x.example/a?k=%zz",
        ),
        (
            "https://x.example/a?utm_source=%6Fpenai",
            "https://x.example/a",
        ),
        (
            "https://x.example/a%zz?utm_source=openai",
            "https://x.example/a%zz?utm_source=openai",
        ),
        (
            "https://x.example/a?utm_source=openai#%zz",
            "https://x.example/a?utm_source=openai#%zz",
        ),
        (
            " https://x.example/a?utm_source=openai",
            " https://x.example/a?utm_source=openai",
        ),
        (
            "https://x.example/a\t?utm_source=openai",
            "https://x.example/a\t?utm_source=openai",
        ),
        (
            "https://x.example:99999/a?utm_source=openai",
            "https://x.example:99999/a?utm_source=openai",
        ),
        (
            "https:/x.example/a?utm_source=openai",
            "https:/x.example/a?utm_source=openai",
        ),
    ] {
        assert_eq!(strip_tracking_param(raw), expected, "{raw:?}");
    }
}
