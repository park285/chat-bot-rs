use chatbot_platform::errorchain::Chain;

use std::path::Path;

use super::super::{Error, LabelCatalog, Renderer, SearchStatus};
use super::{CONFIG, LABELS, answer, catalog, context, rendered, renderer, renderer_with};

const GOLDEN_KO: &str = include_str!("../testdata/render_ko_full.golden.txt");
const GOLDEN_EN: &str = include_str!("../testdata/render_en_no_results.golden.txt");
const GOLDEN_JA: &str = include_str!("../testdata/render_ja_no_results.golden.txt");

fn render_error(
    renderer: &Renderer,
    response: &super::super::AssistantResponse,
    locale: &str,
) -> String {
    renderer
        .render(response, &context(locale))
        .err()
        .map_or_default(|error| error.to_string())
}

#[test]
fn matches_golden_files() {
    let renderer = renderer();
    let cases = [
        (
            "ko",
            answer(
                "정답 본문입니다.",
                Some(SearchStatus::WebSearchUsed),
                &[
                    (
                        "OpenAI Structured Outputs",
                        "https://example.com/structured",
                    ),
                    ("JSON Schema", "https://example.com/schema"),
                ],
            ),
            GOLDEN_KO,
        ),
        (
            "en-US",
            answer(
                "Here is the answer body.",
                Some(SearchStatus::WebSearchNoResults),
                &[],
            ),
            GOLDEN_EN,
        ),
        (
            "ja",
            answer(
                "回答本文です。",
                Some(SearchStatus::WebSearchNoResults),
                &[],
            ),
            GOLDEN_JA,
        ),
    ];
    for (locale, response, golden) in cases {
        assert_eq!(
            rendered(&renderer, &response, locale),
            golden.trim_end_matches('\n'),
            "{locale}"
        );
    }
}

#[test]
fn reordered_and_repeated_sections_share_the_same_source_numbers() {
    let custom = renderer_with(
        "fallback_locale: ko\nsection_order: [sources, search_status, answer_body, unknown, sources]",
        LABELS,
    );
    let response = answer(
        "본문 https://example.com/article https://example.com/a",
        Some(SearchStatus::WebSearchUsed),
        &[
            ("긴 경로", "https://example.com/article"),
            ("짧은 경로", "https://example.com/a"),
        ],
    );
    let sources = "출처: 긴 경로 · 짧은 경로";
    assert_eq!(
        rendered(&custom, &response, "ko"),
        format!("{sources}\n\n본문 [1] [2]\n\n{sources}")
    );
}

#[test]
fn search_status_preserves_repeated_counts_and_unknown_placeholders() {
    let custom = renderer_with(
        "fallback_locale: en\nsection_order: [answer_body, search_status, search_status]",
        "en:\n  search_status:\n    web_search_no_results: '{sourceCount} of {{sourceCount}} {other}'",
    );
    let status = Some(SearchStatus::WebSearchNoResults);
    for (sources, line) in [
        (vec![], "0 of {0} {other}"),
        (
            vec![("A", "https://a.test"), ("A", "https://b.test")],
            "2 of {2} {other}",
        ),
    ] {
        assert_eq!(
            rendered(&custom, &answer("  Body  ", status, &sources), "en"),
            format!("Body\n\n{line}\n\n{line}")
        );
    }
}

#[test]
fn nested_source_urls_are_resolved_in_descending_length_order() {
    let response = answer(
        "https://x.test/?u=https://long.example/article",
        Some(SearchStatus::WebSearchUsed),
        &[
            ("Article", "https://long.example/article"),
            ("Link", "https://x.test/?u=[1]"),
        ],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "[2]\n\n출처: Article · Link"
    );
}

#[test]
fn protects_literal_source_spoiler_delimiters() {
    let response = answer(
        "답변의 ||스포일러||는 유지합니다.",
        Some(SearchStatus::WebSearchUsed),
        &[("공개 ||가격|| 안내", "https://example.com/price")],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "답변의 ||스포일러||는 유지합니다.\n\n출처: 공개 \\|\\|가격\\|\\| 안내"
    );
}

#[test]
fn omits_not_applicable_status_and_uses_chinese_labels() {
    let renderer = renderer();
    let used = answer(
        "这是正文。",
        Some(SearchStatus::WebSearchUsed),
        &[("示例来源", "https://example.com/zh")],
    );
    assert_eq!(
        [
            rendered(
                &renderer,
                &answer("Body only.", Some(SearchStatus::NotApplicable), &[]),
                "ko"
            ),
            rendered(&renderer, &used, "zh"),
            rendered(
                &renderer,
                &answer("这是正文。", Some(SearchStatus::WebSearchNoResults), &[]),
                "zh"
            ),
        ],
        [
            "Body only.",
            "这是正文。\n\n来源: 示例来源",
            "这是正文。\n\n没有可验证的网页来源"
        ]
    );
}

#[test]
fn compacts_verified_citation_links() {
    let renderer = renderer();
    let sources = [("MedlinePlus", "https://example.com/wrist")];
    let markdown = answer(
        "보호대가 도움이 될 수 있습니다. ([MedlinePlus](https://example.com/wrist))",
        Some(SearchStatus::WebSearchUsed),
        &sources,
    );
    let plain = answer(
        "보호대가 도움이 될 수 있습니다. (medlineplus.gov( https://example.com/wrist ))",
        Some(SearchStatus::WebSearchUsed),
        &sources,
    );
    let want = "보호대가 도움이 될 수 있습니다. ([1])\n\n출처: MedlinePlus";
    assert_eq!(
        [
            rendered(&renderer, &markdown, "ko"),
            rendered(&renderer, &plain, "ko")
        ],
        [want, want]
    );
}

#[test]
fn mixed_citation_passes_preserve_unknown_links_and_literal_source_keys() {
    let response = answer(
        "[unknown](https://other.test) [A](https://a.test) b.test(https://b.test) ref-3",
        None,
        &[
            ("A", "https://a.test"),
            ("B", "https://b.test"),
            ("C", "ref-3"),
        ],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "[unknown](https://other.test) [1] [2] [3]\n\n출처: A · B · C"
    );
    let literal = answer("ref-3", None, &[("C", "ref-3")]);
    assert_eq!(rendered(&renderer(), &literal, "ko"), "[1]\n\n출처: C");
}

#[test]
fn duplicate_source_urls_keep_the_first_number_across_link_formats() {
    let sources = [
        ("A", "https://x.test/1"),
        ("B", "ref:1"),
        ("C", "https://x.test/10"),
        ("D", " https://x.test/1 "),
        ("E", "ref:1"),
    ];
    let response = answer(
        "[문서](https://x.test/1) x.test(https://x.test/1) https://x.test/10 ref:1 https://x.test/1",
        None,
        &sources,
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "[1] [1] [3] [2] [1]\n\n출처: A · B · C · D · E"
    );
}

#[test]
fn raw_links_match_longest_first_even_inside_another_link_or_after_substitution() {
    let sources = [
        ("A", "https://a"),
        ("B", "https://a/1"),
        ("C", "https://a/10"),
        ("D", "https://much-longer.test"),
    ];
    for (body, expected) in [
        ("https://a/10 https://a/1 https://a", "[3] [2] [1]"),
        ("https://a/https://much-longer.test", "[1]/[4]"),
        ("https://a/1https://a/100", "[2][3]0"),
    ] {
        let response = answer(body, None, &sources);
        assert_eq!(
            rendered(&renderer(), &response, "ko"),
            format!("{expected}\n\n출처: A · B · C · D")
        );
    }
    let response = answer(
        "https://b/https://much-longer.test",
        None,
        &[("A", "https://much-longer.test"), ("B", "https://b/[1]")],
    );
    assert_eq!(rendered(&renderer(), &response, "ko"), "[2]\n\n출처: A · B");
}

#[test]
fn citation_delimiters_distinguish_parentheses_in_labels_and_urls() {
    let response = answer(
        "[자료 (개정)](https://a.test/(path) site.org(\tHTTPS://b.test/(next \n)",
        None,
        &[("A", "https://a.test/(path"), ("B", "HTTPS://b.test/(next")],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "[1] [2]\n\n출처: A · B"
    );
}

#[test]
fn malformed_markdown_keeps_match_boundaries_for_the_next_link() {
    let sources = [("자료", "https://x.test")];
    for (body, wanted) in [
        ("[겉](https://a[안 쪽](https://x.test)", "[겉](https://a[1]"),
        (
            "[겉](https://a[안](https://x.test)",
            "[겉](https://a[안]([1])",
        ),
        ("[](https://x.test) [[x](https://x.test)", "[]([1]) [1]"),
        ("[x](https://) [y](https://x.test)", "[x](https://) [1]"),
        ("[x](https://x.test\u{b})", "[1]"),
    ] {
        assert_eq!(
            rendered(&renderer(), &answer(body, None, &sources), "ko"),
            format!("{wanted}\n\n출처: 자료"),
            "{body}"
        );
    }
}

#[test]
fn citation_markers_rematch_the_isolated_match() {
    let renderer = renderer();
    let sources = [
        ("Example", "https://example.com/a"),
        ("X", "https://x.example"),
    ];
    for (body, marked) in [
        ("_\u{212a}(https://example.com/a)", "_\u{212a}([1])"),
        ("_\u{17f}(https://example.com/a)", "_\u{17f}([1])"),
        ("x\u{212a}(https://example.com/a)", "[1]"),
        ("_\u{212a}(https://x.example(https://example.com/a)", "_[1]"),
    ] {
        let response = answer(body, None, &sources);
        assert_eq!(
            rendered(&renderer, &response, "ko"),
            format!("{marked}\n\n출처: Example \u{b7} X"),
            "{body:?}"
        );
    }
}

#[test]
fn plain_links_preserve_boundaries_across_ascii_and_folded_hosts() {
    let renderer = renderer();
    let sources = [("A", "https://a.org"), ("B", "https://b.org")];
    let longest = "a".repeat(253);
    for (body, marked) in [
        (
            "x.y(https://a.org)_a(https://b.org) a(https://a.org)".to_owned(),
            "[1]_a([2]) [1]".to_owned(),
        ),
        (
            "a(https://a.org)\u{212a}b(HTTPS://b.org) www.ſ( https://b.org )".to_owned(),
            "[1]\u{212a}b(HTTPS://b.org) [2]".to_owned(),
        ),
        (
            format!(
                "{longest}(https://a.org) www.{longest}(https://b.org) x{longest}(https://b.org)"
            ),
            format!("[1] [2] x{longest}([2])"),
        ),
        (
            "foo(https://b.org)한a(https://a.org) a(https://a.org(https://b.org)".to_owned(),
            "[2]한[1] a([1]([2])".to_owned(),
        ),
    ] {
        assert_eq!(
            rendered(&renderer, &answer(&body, None, &sources), "ko"),
            format!("{marked}\n\n출처: A · B"),
            "{body}"
        );
    }
}

#[test]
fn source_identity_uses_single_character_lowercase_and_first_url_number() {
    let renderer = renderer();
    let sources = [
        ("İ", "https://a.org"),
        ("i", "https://b.org"),
        ("S", "https://a.org"),
        ("ſ", "https://c.org"),
        ("K", "https://d.org"),
        ("\u{212a}", "https://e.org"),
    ];
    for (count, suffix) in [(4, ""), (6, " · K")] {
        let response = answer(
            "a(https://a.org) [b](https://b.org) https://c.org",
            None,
            &sources[..count],
        );
        assert_eq!(
            rendered(&renderer, &response, "ko"),
            format!("[1] [1] [3]\n\n출처: İ · S · ſ{suffix}")
        );
    }
}

#[test]
fn repeated_answer_sections_keep_replaced_citations_and_truncated_labels() {
    let custom = renderer_with(
        "fallback_locale: ko\nsection_order: [answer_body, sources, answer_body]",
        LABELS,
    );
    let prefix = "字".repeat(38);
    let title = format!(
        "{prefix}[ \t \u{3000} 끝{} https://late.org",
        "한".repeat(150)
    );
    let response = answer("[자료](https://a.org)", None, &[(&title, "https://a.org")]);
    assert_eq!(
        rendered(&custom, &response, "ko"),
        format!("[1]\n\n출처: {prefix}\\[…\n\n[1]")
    );
}

#[test]
fn summarizes_sources_on_one_line_without_urls() {
    let long_title = "가".repeat(45);
    let response = answer(
        "본문 (https://example.com/dup/subpath) (https://example.com/dup) (https://vertexaisearch.cloud.google.com/grounding-api-redirect/opaque)",
        Some(SearchStatus::WebSearchUsed),
        &[
            ("Vertex [source]", "https://example.com/dup"),
            (
                "vertex [source] (https://example.com/dup/subpath)",
                "https://example.com/dup/subpath",
            ),
            (
                "https://www.docs.example.com/spec/very/long/path",
                "https://vertexaisearch.cloud.google.com/grounding-api-redirect/opaque",
            ),
            (&long_title, "https://example.com/long"),
        ],
    );
    let want = format!(
        "본문 ([1]) ([1]) ([2])\n\n출처: Vertex \\[source\\] \u{b7} docs.example.com \u{b7} {}\u{2026}",
        "가".repeat(40)
    );
    assert_eq!(rendered(&renderer(), &response, "ko"), want);
}

#[test]
fn unlinked_sources_number_literal_keys_after_folding_and_escaping_labels() {
    let response = answer(
        "첫째 ref-1, 둘째 ref-2, 셋째 ref-3",
        None,
        &[
            ("  자료 K  ", "https://example.com/doc"),
            ("자료\t  \u{212a}", "ref-1"),
            ("자료 [부록]", "ref-2"),
            ("  자료　[부록] ", "ref-3"),
        ],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        "첫째 [1], 둘째 [2], 셋째 [2]\n\n출처: 자료 K · 자료 \\[부록\\]"
    );
}

#[test]
fn label_limit_follows_whitespace_and_url_removal_before_escaping() {
    let prefix = "가".repeat(38);
    let marked = format!(" {prefix}\t  [다음]");
    let linked = format!("{prefix} \u{2003}https://example.com/long   나");
    let response = answer(
        "본문",
        None,
        &[
            (&marked, "https://example.com/one"),
            (&linked, "https://example.com/two"),
        ],
    );
    assert_eq!(
        rendered(&renderer(), &response, "ko"),
        format!("본문\n\n출처: {prefix} \\[\u{2026} · {prefix} 나")
    );
}

#[test]
fn late_urls_only_affect_labels_when_removal_can_change_the_prefix() {
    let prefix = "字".repeat(40);
    let wide = "\u{20000}".repeat(40);
    for (title, expected) in [
        (
            format!("{prefix}가{} https://x", "나".repeat(200)),
            format!("{prefix}…"),
        ),
        (
            format!("{prefix}{}https://x", "-".repeat(200)),
            prefix.clone(),
        ),
        (
            format!("--{prefix}{} https://x", "나".repeat(200)),
            format!("{prefix}…"),
        ),
        (format!("{wide}http\u{17f}://example.org/document"), wide),
    ] {
        let response = answer("본문", None, &[(&title, "https://a.test")]);
        assert_eq!(
            rendered(&renderer(), &response, "ko"),
            format!("본문\n\n출처: {expected}")
        );
    }
}

#[test]
fn config_defaults_and_fallback_locale() {
    let ko_fallback = renderer_with("fallback_locale: ko\n", LABELS);
    let response = answer(
        "본문",
        Some(SearchStatus::WebSearchNoResults),
        &[("출처 문서", "https://example.com/doc")],
    );
    assert_eq!(
        rendered(&ko_fallback, &response, "fr-FR"),
        "본문\n\n출처: 출처 문서\n\n확인 가능한 웹 출처 없음"
    );
    for raw in [
        "section_order:\n  - answer_body\n",
        "fallback_locale: \"  \"\n",
        "",
    ] {
        assert!(
            matches!(
                Renderer::from_yaml(raw, catalog(LABELS)),
                Err(Error::FallbackLocaleRequired)
            ),
            "{raw:?}"
        );
    }
    assert_eq!(
        Renderer::from_yaml("fallback_locale: fr\n", catalog(LABELS))
            .err()
            .map_or_default(|error| error.to_string()),
        "new renderer: labels for fallback_locale \"fr\" not found"
    );
}

#[test]
fn locale_resolution_prefers_exact_then_base_then_normalized_fallback() {
    let labels = catalog(
        "en-us:\n  sources_title: US\nen:\n  sources_title: EN\nko-kr:\n  sources_title: KO\n'':\n  sources_title: Empty\n",
    );
    for (locale, title) in [
        (" EN_us ", "US"),
        ("en-AU", "EN"),
        ("", "KO"),
        ("-US", "KO"),
    ] {
        assert_eq!(
            labels
                .resolve(locale, " KO_kr ")
                .ok()
                .map(|label| label.sources_title.as_str()),
            Some(title)
        );
    }
}

#[test]
fn base_only_locales_keep_whitespace_inside_tags_and_never_shorten_the_fallback() {
    let labels = catalog("ko:\n  sources_title: KO\nen:\n  sources_title: EN\n");
    for (locale, expected) in [(" KO_kr ", "KO"), (" ko -kr ", "EN"), ("_kr", "EN")] {
        let resolved = labels.resolve(locale, " en ").unwrap();
        assert_eq!(resolved.sources_title, expected);
    }
    assert!(matches!(
        labels.resolve("fr", "en-US"),
        Err(Error::LabelsNotFound(_))
    ));
}

#[test]
fn custom_config_listing_timestamp_renders_without_that_line() {
    let renderer = renderer_with(
        "fallback_locale: en\ntimestamp_format: '[{currentTime}] KST'\nsection_order: [timestamp, answer_body]\n",
        LABELS,
    );
    assert_eq!(
        rendered(&renderer, &answer("Body", None, &[]), "en"),
        "Body"
    );
}

#[test]
fn label_catalog_rejects_empty_and_duplicate_locales() {
    assert!(matches!(
        LabelCatalog::from_yaml(""),
        Err(Error::EmptyCatalog)
    ));
    assert!(matches!(
        LabelCatalog::from_yaml("ko:\n  sources_title: a\nko:\n  sources_title: b\n"),
        Err(Error::Yaml(..))
    ));
    assert_eq!(
        catalog(LABELS)
            .resolve("ko-KR", "en")
            .map(|labels| labels.sources_title.clone())
            .ok(),
        Some("출처".to_owned())
    );
}

#[test]
fn unavailable_status_cannot_be_silently_lost() {
    let missing_label = LABELS.replace(
        "    web_search_unavailable: \"웹 검색을 완료하지 못해 외부 근거를 확인하지 못했습니다.\"\n",
        "",
    );
    let renderers = [
        renderer_with(CONFIG, &missing_label),
        renderer_with(
            "fallback_locale: en\nsearch_status:\n  omit_when: [web_search_unavailable]\n",
            LABELS,
        ),
        renderer_with(
            "fallback_locale: en\nsection_order: [answer_body, sources]\n",
            LABELS,
        ),
    ];
    let unavailable = answer(
        "Answer without web verification.",
        Some(SearchStatus::Unavailable),
        &[],
    );
    let unrelated = answer(
        "Answer without web verification.",
        Some(SearchStatus::NotApplicable),
        &[],
    );
    for renderer in &renderers {
        assert_eq!(
            render_error(renderer, &unavailable, "ko"),
            "render response: unavailable search status must have a visible localized label"
        );
        assert!(renderer.render(&unrelated, &context("ko")).is_ok());
    }
}

#[test]
fn loads_repository_config_files() {
    let configs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs");
    let labels = LabelCatalog::load(&configs.join("ui_labels.yml"))
        .unwrap_or_else(|error| panic!("labels: {error}"));
    let renderer = Renderer::load(&configs.join("response_renderer.yml"), labels)
        .unwrap_or_else(|error| panic!("renderer: {error}"));
    assert_eq!(
        rendered(
            &renderer,
            &answer("Body", Some(SearchStatus::WebSearchNoResults), &[]),
            "en"
        ),
        "Body\n\nNo verifiable web sources"
    );
    assert!(
        LabelCatalog::load(&configs.join("missing.yml"))
            .err()
            .map_or_default(|error| Chain(&error).to_string())
            .starts_with("read label catalog: ")
    );
}

#[test]
fn null_yaml_list_entries_are_dropped() {
    let response = answer("b", Some(SearchStatus::WebSearchNoResults), &[]);
    assert_eq!(
        [
            "fallback_locale: en\nsection_order: [~]\n",
            "fallback_locale: en\nsection_order: [~, answer_body]\n",
        ]
        .map(|config| rendered(&renderer_with(config, LABELS), &response, "en")),
        ["b\n\nNo verifiable web sources", "b"]
    );
}
