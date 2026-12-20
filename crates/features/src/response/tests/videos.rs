use chatbot_platform::errorchain::Chain;

use super::super::{AssistantResponse, Renderer, SearchStatus};
use super::{CONFIG, LABELS, answer, context, rendered, renderer, renderer_with};

type Case<'a> = (Renderer, &'a [String], &'static str);

fn with_videos(urls: &[String]) -> AssistantResponse {
    let mut response = answer("Video answer.", Some(SearchStatus::NotApplicable), &[]);
    response.input_video_urls = urls.to_vec();
    response
}

fn numbered_videos(query: &str) -> Vec<String> {
    (0..10)
        .map(|index| format!("https://youtu.be/video{index:06}{query}"))
        .collect()
}

#[test]
fn canonicalizes_all_ten_videos_in_a_separate_section() {
    let mut urls = numbered_videos("?t=30&si=tracking");
    urls.push(" https://www.youtube.com/watch?v=video000000&list=playlist ".to_owned());
    let response = with_videos(&urls);
    let renderer = renderer();
    for (locale, heading) in [
        ("ko", "입력 영상"),
        ("en", "Input videos"),
        ("ja", "入力動画"),
        ("zh", "输入视频"),
    ] {
        let lines: Vec<String> = (0..10)
            .map(|index| {
                format!(
                    "{}. <https://www.youtube.com/watch?v=video{index:06}>",
                    index + 1
                )
            })
            .collect();
        assert_eq!(
            rendered(&renderer, &response, locale),
            format!("Video answer.\n\n{heading}\n{}", lines.join("\n"))
        );
    }
}

#[test]
fn input_videos_cannot_silently_lose_evidence() {
    let single = vec!["https://youtu.be/J-uSa6gguww".to_owned()];
    let mut invalid = single.clone();
    invalid.push("https://youtube.com@evil.example/watch?v=J-uSa6gguww".to_owned());
    let mut overflow = single.clone();
    overflow.extend(numbered_videos(""));
    let hidden_heading = LABELS.replace(
        "  input_videos_title: \"Input videos\"",
        "  input_videos_title: \" \"",
    );
    let cases: [Case<'_>; 4] = [
        (
            renderer_with(CONFIG, &hidden_heading),
            &single,
            "render response: input videos must have a visible localized section",
        ),
        (
            renderer_with(
                "fallback_locale: en\nsection_order: [answer_body, search_status]\n",
                LABELS,
            ),
            &single,
            "render response: input videos must have a visible localized section",
        ),
        (
            renderer(),
            &invalid,
            "render response: invalid input video: ",
        ),
        (
            renderer(),
            &overflow,
            "render response: at most ten YouTube videos can be attached to one request",
        ),
    ];
    for (renderer, urls, want) in cases {
        let error = renderer
            .render(&with_videos(urls), &context("en"))
            .err()
            .map_or_default(|error| Chain(&error).to_string());
        assert!(error.starts_with(want), "{error}");
        assert!(renderer.render(&with_videos(&[]), &context("en")).is_ok());
    }
}

#[test]
fn rejects_untrusted_video_destinations() {
    let renderer = renderer();
    for raw in [
        "javascript:alert(1)",
        "https://evil.example/watch?v=J-uSa6gguww",
        "https://youtube.com:8443/watch?v=J-uSa6gguww",
        "https://user:password@youtube.com/watch?v=J-uSa6gguww",
        "https://www.youtube.com/watch?v=short",
        "https://www.youtube.com/watch?v=J-uSa6gguww&v=video000000",
        "https://youtu.be/J-uSa6gguww\nInjected heading",
    ] {
        let response = with_videos(&["https://youtu.be/J-uSa6gguww".to_owned(), raw.to_owned()]);
        assert!(renderer.render(&response, &context("en")).is_err(), "{raw}");
    }
}
