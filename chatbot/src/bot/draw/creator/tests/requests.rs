use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bot::draw::tests::support::{BRIEF, edit_reply, fixture, grounding_reply, image_reply};
use crate::bot::types::ImageDownloadResult;
use crate::openaicompat::tests::support::{Captured, deadline};

const CREATOR: &str = include_str!("../../testdata/creator.json");

#[derive(Deserialize)]
struct Golden {
    previous: Previous,
    generate_prompt: String,
}

#[derive(Deserialize)]
struct Previous {
    grounding: Value,
    generate: Value,
    edit: Value,
}

fn golden() -> Golden {
    serde_json::from_str(CREATOR).expect("creator golden")
}

fn multipart(captured: &Captured) -> Value {
    let content_type = captured.header("content-type").expect("content type");
    let boundary = content_type.split_once("boundary=").expect("boundary").1;
    let body = String::from_utf8_lossy(&captured.body).into_owned();
    let mut fields = BTreeMap::new();
    for part in body.split(&format!("--{boundary}")) {
        let Some((head, value)) = part.split_once("\r\n\r\n") else {
            continue;
        };
        let value = value.strip_suffix("\r\n").unwrap_or(value);
        let attribute = |name: &str| {
            head.split(&format!("{name}=\""))
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .map(str::to_owned)
        };
        let name = attribute("name").expect("part name");
        let field = match attribute("filename") {
            Some(filename) => {
                let kind = head
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Type: "))
                    .unwrap_or_default();
                json!({"filename": filename, "content_type": kind, "bytes": value})
            }
            None => json!([value]),
        };
        fields.insert(name, field);
    }
    json!(fields)
}

#[tokio::test]
async fn generation_requests_match_the_shared_contract() {
    let (server, creator) = fixture(1, vec![grounding_reply(1, BRIEF), image_reply()]).await;
    let grounded = creator
        .ground("  보라색 고양이  ", deadline())
        .await
        .expect("grounded");
    let image = creator
        .generate(&grounded, "  System rules.  ", deadline())
        .await
        .expect("image");
    assert_eq!(image.image.data, &b"hello"[..]);
    let golden = golden();
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].json(), golden.previous.grounding);
    let mut expected = golden.previous.generate;
    expected["input"][0]["content"][0]["text"] = Value::String(golden.generate_prompt);
    assert_eq!(requests[1].json(), expected);
}

#[tokio::test]
async fn edit_requests_match_the_shared_contract() {
    let (server, creator) = fixture(1, vec![edit_reply()]).await;
    let base = ImageDownloadResult {
        data: b"PNGDATA".to_vec().into(),
        mime_type: "image/png".to_owned(),
    };
    let image = creator
        .edit("  모자 추가  ", base, deadline())
        .await
        .expect("edited");
    assert_eq!(image.image.data, &b"hello"[..]);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].request_line().contains("/v1/images/edits"));
    assert_eq!(multipart(&requests[0]), golden().previous.edit);
}

fn gemini_test_creator(url: &str) -> crate::bot::draw::creator::Creator {
    use std::sync::Arc;
    use std::time::Duration;

    use crate::ai::exchange::tests::support::{http, policy};
    use crate::bot::draw::creator::{Creator, ImageSettings};
    use crate::vertexai::{Client, GeminiSettings, ImageThinkingLevel};

    let client = Arc::new(
        Client::gemini(
            GeminiSettings {
                base_url: url,
                api_key: "test-gemini-key",
                model: "gemini-nano-banana-3",
                thinking_level: "low",
            },
            http(),
            policy(1, None),
        )
        .expect("gemini client"),
    );
    Creator::gemini(
        client,
        ImageSettings {
            model: "gemini-nano-banana-3".to_owned(),
            edit_model: "gemini-nano-banana-3".to_owned(),
            size: "2K".to_owned(),
            aspect_ratio: String::new(),
            thinking_level: ImageThinkingLevel::Medium,
            quality: "high".to_owned(),
            moderation: "low".to_owned(),
            grounding_timeout: Duration::from_secs(5),
        },
    )
}

#[tokio::test]
async fn gemini_creator_grounds_inline_in_a_single_request() {
    use crate::ai::exchange::tests::support::{Reply, Stub};

    let reply = Reply::json(
        200,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"inlineData":{"mimeType":"image/png","data":"aGVsbG8="}}]},"finishReason":"STOP"}],"modelVersion":"gemini-nano-banana-3"}"#,
    );
    let stub = Stub::start(vec![reply]).await;
    let creator = gemini_test_creator(&stub.url);
    let grounded = creator
        .ground("  보라색 고양이  ", deadline())
        .await
        .expect("passthrough ground");
    assert_eq!(grounded.as_str(), "보라색 고양이");
    assert!(stub.captured().is_empty());

    let image = creator
        .generate(&grounded, "System rules.", deadline())
        .await
        .expect("generated");
    assert_eq!(image.image.data, &b"hello"[..]);
    assert_eq!(image.image.mime_type, "image/png");
    let captured = stub.captured();
    assert_eq!(captured.len(), 1);
    assert_eq!(
        captured[0].target,
        "/v1beta/models/gemini-nano-banana-3:generateContent"
    );
    let body = captured[0].json();
    assert_eq!(
        body["tools"],
        json!([{"googleSearch": {"searchTypes": {"webSearch": {}, "imageSearch": {}}}}])
    );
    assert_eq!(
        body["generationConfig"]["imageConfig"],
        json!({"imageSize": "2K"})
    );
}
