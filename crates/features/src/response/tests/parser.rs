use super::super::{Artifact, Error, Invalid, Mode, Source, inspect, parse};
use std::assert_matches;

fn parse_error(raw: &str) -> String {
    parse(raw).err().map_or_default(|error| error.to_string())
}

#[test]
fn strict_json_answer_is_parsed_and_normalized() {
    let parsed = parse(
        r#" {"response_mode":" answer ","answer_body":"  본문 ","sources":[{"title":" 출처 ","url":" https://example.com "}]} "#,
    );
    let parsed = parsed.unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        (
            parsed.response_mode,
            parsed.answer_body.as_str(),
            parsed.sources
        ),
        (
            Mode::Answer,
            "본문",
            vec![Source {
                title: "출처".to_owned(),
                url: "https://example.com".to_owned(),
            }]
        )
    );
}

#[test]
fn inspection_and_parsing_agree_on_every_payload() {
    for (raw, accepted) in [
        (r#" {"response_mode":"answer","answer_body":"본문"} "#, true),
        (
            r#"{"response_mode":"answer","answer_body":"본문","unknown":1}"#,
            true,
        ),
        (" \n ", false),
        ("null", false),
        (r#"{"response_mode":"answer","answer_body":true}"#, false),
        (r#"{"response_mode":"answer","answer_body":""}"#, false),
    ] {
        let parsed = parse(raw);
        assert_eq!(parsed.is_ok(), accepted, "{raw}");
        let inspected = inspect(raw).response;
        assert_eq!(format!("{inspected:?}"), format!("{parsed:?}"), "{raw}");
    }
}

#[test]
fn model_cannot_set_application_owned_fields() {
    for extra in [
        r#""search_status":"web_search_used""#,
        r#""search_status":"invalid""#,
        r#""input_video_urls":["https://www.youtube.com/watch?v=J-uSa6gguww"]"#,
        r#""InputVideoURLs":["https://www.youtube.com/watch?v=J-uSa6gguww"]"#,
        r#""related_concepts":["과거 저장 응답의 잔존 키"]"#,
        r#""active_stance":"비공개 내면 판단""#,
    ] {
        let raw =
            format!(r#"{{"response_mode":"answer","answer_body":"본문",{extra},"sources":[]}}"#);
        let parsed = parse(&raw).unwrap_or_else(|error| panic!("{extra}: {error}"));
        assert_eq!(
            (
                parsed.search_status,
                parsed.input_video_urls.len(),
                parsed.answer_body.as_str()
            ),
            (None, 0, "본문"),
            "{extra}"
        );
    }
}

#[test]
fn artifact_payload_is_lowercased_and_trimmed() {
    let parsed = parse(
        r#"{"response_mode":"artifact","answer_body":"요청하신 파일입니다.","artifact":{"format":" CODE ","file_name":" hello.go ","language":"GO","content":"package main\n"},"sources":null}"#,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        (parsed.response_mode, parsed.artifact, parsed.sources),
        (
            Mode::Artifact,
            Some(Artifact {
                format: "code".to_owned(),
                file_name: "hello.go".to_owned(),
                language: "go".to_owned(),
                content: "package main\n".to_owned(),
            }),
            Vec::new()
        )
    );
}

#[test]
fn invalid_payloads_are_rejected() {
    let base = r#""response_mode":"answer","answer_body":"본문""#;
    for raw in [
        String::new(),
        "Here is the JSON:\n```json\n{\"response_mode\":\"answer\",\"answer_body\":\"본문\"}\n```".to_owned(),
        format!("{{{base}}}\n추가 설명 }}"),
        "{\"tool_name\":\"web_search\"}\n<result>\nx\n</result>\n\n{\"answer_body\":\"a\",\"sources\":[]}".to_owned(),
        format!("{{{base},\"x\":1,\"x\":2}}"),
        format!("{{{base},\"u\":[{{\"a\":1,\"b\":{{\"c\":1,\"c\":2}}}}]}}"),
        format!("{{{base},\"\\u0061\":1,\"a\":2}}"),
        r#"{"Response_Mode":"answer","answer_body":"본문"}"#.to_owned(),
        r#"{"response_mode":"answer","answer_body":true}"#.to_owned(),
        format!("{{{base},\"sources\":[null]}}"),
    ] {
        assert!(parse(&raw).is_err(), "{raw}");
    }
}

#[test]
fn arrays_never_stand_in_for_objects() {
    let base = r#""response_mode":"artifact","answer_body":"본문""#;
    for raw in [
        "[]".to_owned(),
        r#"["answer","본문"]"#.to_owned(),
        format!("{{{base},\"artifact\":[\"txt\",\"x.txt\",\"\",\"x\"]}}"),
        format!("{{{base},\"artifact\":[]}}"),
        r#"{"response_mode":"answer","answer_body":"본문","sources":[["t","https://example.com"]]}"#
            .to_owned(),
    ] {
        assert_matches!(parse(&raw), Err(Error::Json(_)), "{raw}");
    }
}

#[test]
fn validation_errors_have_stable_messages() {
    let prefix = "parse response strict json: validate assistant response: ";
    let artifact = "validate response artifact: ";
    assert_eq!(
        [
            parse_error(r#"{"response_mode":"answer","answer_body":"","sources":[]}"#),
            parse_error(r#"{"response_mode":"artifact","answer_body":"파일","sources":[]}"#),
            parse_error(
                r#"{"response_mode":"answer","answer_body":"본문","artifact":{"format":"txt","file_name":"x.txt","language":"","content":"x"},"sources":[]}"#
            ),
            parse_error(
                r#"{"response_mode":"artifact","answer_body":"파일","artifact":{"format":"txt","file_name":"x.txt","language":"","content":""},"sources":[]}"#
            ),
            parse_error(
                r#"{"response_mode":"answer","answer_body":"b","sources":[{"title":"t","url":" "}]}"#
            ),
            parse_error(r#"{"response_mode":"Answer","answer_body":"b"}"#),
            parse_error("  "),
        ],
        [
            format!("{prefix}answer_body must not be empty"),
            format!("{prefix}{artifact}artifact is required for artifact response_mode"),
            format!("{prefix}{artifact}artifact must be absent unless response_mode is artifact"),
            format!("{prefix}{artifact}artifact.content must not be empty"),
            format!("{prefix}sources[0].url must not be empty"),
            format!("{prefix}invalid response_mode \"Answer\""),
            "parse response: empty payload".to_owned(),
        ]
    );
    assert_matches!(
        parse(r#"{"response_mode":"answer","answer_body":"b","sources":[{"url":"u"}]}"#),
        Err(Error::ParseValidation(Invalid::EmptySourceTitle(0))),
    );
}
