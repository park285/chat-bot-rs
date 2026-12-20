use chatbot_observability::analytics::{ImageUsage, Observation, Outcome, Provider};
use serde_json::json;

use super::{GEMINI_KEY, Setup, gemini, token_reply, vertex};
use crate::{ImageError, ImageRequest, ImageThinkingLevel};
use chatbot_provider::ai::InputImage;
use chatbot_provider::ai::exchange::fixture::{Captured, Reply, Stub, deadline};

const NANO_BANANA_3: &str = "gemini-nano-banana-3";
const PNG_B64: &str = "iVBORw0KGgo=";

fn image_json_reply() -> Reply {
    Reply::json(
        200,
        &json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        {"text": "thinking notes", "thought": true},
                        {"inlineData": {"mimeType": "image/png", "data": "dGhvdWdodA=="}, "thought": true},
                        {"text": "  완성했습니다  "},
                        {"inlineData": {"mimeType": "IMAGE/PNG", "data": PNG_B64}}
                    ]
                },
                "finishReason": "STOP",
                "groundingMetadata": {
                    "webSearchQueries": ["sakura"],
                    "imageSearchQueries": ["sakura photo"]
                }
            }],
            "usageMetadata": {
                "promptTokenCount": 120,
                "candidatesTokenCount": 1700,
                "thoughtsTokenCount": 200,
                "totalTokenCount": 2020,
                "promptTokensDetails": [{"modality": "TEXT", "tokenCount": 120}],
                "candidatesTokensDetails": [
                    {"modality": "TEXT", "tokenCount": 20},
                    {"modality": "IMAGE", "tokenCount": 1680}
                ],
                "trafficType": "ON_DEMAND"
            },
            "modelVersion": NANO_BANANA_3
        })
        .to_string(),
    )
}

fn assert_grounded_gemini_wire(captured: &Captured, observation: &Observation) {
    let body = captured.json();
    assert_eq!(
        (captured.target.as_str(), captured.header("x-goog-api-key")),
        (
            "/v1beta/models/gemini-nano-banana-3:generateContent",
            Some(GEMINI_KEY)
        )
    );
    assert_eq!(
        (
            &body["generationConfig"],
            &body["tools"],
            &body["toolConfig"],
            &body["systemInstruction"],
        ),
        (
            &json!({
                "responseModalities": ["TEXT", "IMAGE"],
                "thinkingConfig": {"thinkingLevel": "MEDIUM", "includeThoughts": false},
                "imageConfig": {"imageSize": "2K"}
            }),
            &json!([{"googleSearch": {"searchTypes": {"webSearch": {}, "imageSearch": {}}}}]),
            &json!({"includeServerSideToolInvocations": true}),
            &json!({"role": "user", "parts": [{"text": "No watermarks."}]}),
        )
    );
    assert_eq!(
        (
            observation.provider,
            observation.operation.as_str(),
            observation.outcome,
            observation.search_requests,
            observation.additional_cost_unknown,
            observation.usage.input,
            observation.usage.output,
            observation.usage.reasoning_output,
        ),
        (
            Provider::GeminiApi,
            "image_generation",
            Some(Outcome::Succeeded),
            2,
            true,
            120,
            1900,
            200,
        )
    );
}

#[tokio::test]
async fn gemini_image_generation_sends_single_grounded_request_and_ignores_thought_parts() {
    let stub = Stub::start(vec![image_json_reply()]).await;
    let (client, recorded) = gemini(&stub.url);
    let request = ImageRequest {
        prompt: "  벚꽃 풍경  ",
        instructions: Some("  No watermarks.  "),
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: None,
        thinking_level: ImageThinkingLevel::Medium,
        search_grounding: true,
        input_images: &[],
        operation: "image_generation",
    };
    let result = client
        .generate_image(&request, deadline())
        .await
        .expect("generate image");
    assert_eq!(result.model, NANO_BANANA_3);
    assert_eq!(result.text, "완성했습니다");
    assert_eq!(result.mime_type, "image/png");
    assert_eq!(result.image_data, b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        result.billing.image,
        Some(ImageUsage {
            text_input: 120,
            image_input: 0,
            image_output: Some(1680),
        })
    );
    let captured = stub.captured().remove(0);
    let observation = recorded.observations().pop().expect("observation");
    assert_grounded_gemini_wire(&captured, &observation);
}

fn assert_vertex_edit_wire(captured: &Captured, observation: &Observation) {
    let body = captured.json();
    assert_eq!(
        captured.target,
        "/v1/projects/test-project/locations/global/publishers/google/models/gemini-nano-banana-3:generateContent"
    );
    assert_eq!(
        (
            body.get("tools").is_none(),
            body.get("toolConfig").is_none(),
            &body["generationConfig"]["imageConfig"],
            &body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            &body["contents"][0]["parts"][1]["inlineData"]["data"],
        ),
        (
            true,
            true,
            &json!({"imageSize": "2K", "aspectRatio": "16:9"}),
            &json!("HIGH"),
            &json!(PNG_B64),
        )
    );
    assert_eq!(
        (
            observation.provider,
            observation.region.as_str(),
            observation.operation.as_str(),
            observation.search_requests,
            observation.additional_cost_unknown,
        ),
        (Provider::Vertex, "global", "image_edit", 0, false)
    );
}

#[tokio::test]
async fn vertex_image_edit_sends_inline_image_without_search_tool() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![image_json_reply()]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "standard");
    let input = [InputImage {
        data: b"\x89PNG\r\n\x1a\n".to_vec().into(),
        mime_type: "image/png".to_owned(),
        detail: "auto".to_owned(),
    }];
    let request = ImageRequest {
        prompt: "모자 추가",
        instructions: Some("Keep framing."),
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: Some("16:9"),
        thinking_level: ImageThinkingLevel::High,
        search_grounding: false,
        input_images: &input,
        operation: "image_edit",
    };
    client
        .generate_image(&request, deadline())
        .await
        .expect("edit image");
    let captured = stub.captured().remove(0);
    let observation = recorded.observations().pop().expect("observation");
    assert_vertex_edit_wire(&captured, &observation);
}

#[tokio::test]
async fn image_refusal_and_missing_image_are_classified_distinctly() {
    let refused_safety = Reply::json(200, r#"{"candidates":[{"finishReason":"IMAGE_SAFETY"}]}"#);
    let refused_prompt = Reply::json(
        200,
        r#"{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"}}"#,
    );
    let no_image = Reply::json(
        200,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"설명만 있습니다"}]},"finishReason":"STOP"}]}"#,
    );
    let stub = Stub::start(vec![refused_safety, refused_prompt, no_image]).await;
    let (client, _) = gemini(&stub.url);
    let request = ImageRequest {
        prompt: "draw",
        instructions: None,
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: None,
        thinking_level: ImageThinkingLevel::Minimal,
        search_grounding: true,
        input_images: &[],
        operation: "image_generation",
    };
    let err1 = client
        .generate_image(&request, deadline())
        .await
        .unwrap_err();
    assert!(matches!(err1, ImageError::Refused(ref reason) if reason == "IMAGE_SAFETY"));
    assert!(!err1.never_sent());
    let err2 = client
        .generate_image(&request, deadline())
        .await
        .unwrap_err();
    assert!(matches!(err2, ImageError::Refused(ref reason) if reason == "PROHIBITED_CONTENT"));
    let err3 = client
        .generate_image(&request, deadline())
        .await
        .unwrap_err();
    assert!(matches!(err3, ImageError::NoImage));
}

#[tokio::test]
async fn image_input_mime_validation_and_never_sent_contract() {
    let stub = Stub::start(vec![image_json_reply(), image_json_reply()]).await;
    let (client, _) = gemini(&stub.url);
    let mut req = ImageRequest {
        prompt: "edit",
        instructions: None,
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: None,
        thinking_level: ImageThinkingLevel::Medium,
        search_grounding: false,
        input_images: &[],
        operation: "image_edit",
    };

    let gif = [InputImage {
        data: b"GIF89a".to_vec().into(),
        mime_type: "image/gif".to_owned(),
        detail: "auto".to_owned(),
    }];
    req.input_images = &gif;
    let err = client.generate_image(&req, deadline()).await.unwrap_err();
    assert!(matches!(err, ImageError::Build(_)));
    assert!(err.never_sent());
    assert!(stub.captured().is_empty());

    let param_jpeg = [InputImage {
        data: b"\xff\xd8\xff\xe0".to_vec().into(),
        mime_type: "IMAGE/JPG; charset=utf-8".to_owned(),
        detail: "auto".to_owned(),
    }];
    req.input_images = &param_jpeg;
    client.generate_image(&req, deadline()).await.expect("jpeg");

    let sniffed_png = [InputImage {
        data: b"\x89PNG\r\n\x1a\n".to_vec().into(),
        mime_type: String::new(),
        detail: "auto".to_owned(),
    }];
    req.input_images = &sniffed_png;
    client.generate_image(&req, deadline()).await.expect("png");

    let captured = stub.captured();
    assert_eq!(
        captured[0].json()["contents"][0]["parts"][1]["inlineData"]["mimeType"],
        json!("image/jpeg")
    );
    assert_eq!(
        captured[1].json()["contents"][0]["parts"][1]["inlineData"]["mimeType"],
        json!("image/png")
    );
}

#[tokio::test]
async fn image_search_tool_invocation_and_output_mime_filtering() {
    let tool_search = Reply::json(
        200,
        &json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        {"toolCall": {"toolType": "GOOGLE_SEARCH_IMAGE", "args": {"queries": ["cat", "kitten"]}}},
                        {"inlineData": {"mimeType": "application/octet-stream", "data": PNG_B64}},
                        {"inlineData": {"mimeType": "image/webp; charset=binary", "data": PNG_B64}}
                    ]
                },
                "finishReason": "STOP"
            }],
            "modelVersion": NANO_BANANA_3
        })
        .to_string(),
    );
    let stub = Stub::start(vec![tool_search]).await;
    let (client, recorded) = gemini(&stub.url);
    let request = ImageRequest {
        prompt: "cat",
        instructions: None,
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: None,
        thinking_level: ImageThinkingLevel::Medium,
        search_grounding: true,
        input_images: &[],
        operation: "image_generation",
    };

    let result = client
        .generate_image(&request, deadline())
        .await
        .expect("ok");
    assert_eq!(result.mime_type, "image/webp");
    let observation = recorded.observations().pop().expect("obs");
    assert_eq!(observation.search_requests, 2);
    assert!(observation.additional_cost_unknown);
}

fn grounded_image_request(prompt: &str) -> ImageRequest<'_> {
    ImageRequest {
        prompt,
        instructions: None,
        model: Some(NANO_BANANA_3),
        size: Some("2K"),
        aspect_ratio: None,
        thinking_level: ImageThinkingLevel::Medium,
        search_grounding: true,
        input_images: &[],
        operation: "image_generation",
    }
}

#[tokio::test]
async fn image_partial_usage_and_terminal_error_classification() {
    let refused_with_usage = Reply::json(
        200,
        &json!({
            "candidates": [{"finishReason": "IMAGE_SAFETY"}],
            "usageMetadata": {"promptTokenCount": 80, "thoughtsTokenCount": 40},
            "modelVersion": NANO_BANANA_3
        })
        .to_string(),
    );
    let replies = vec![
        refused_with_usage,
        Reply::json(200, r#"{"candidates":[{"finishReason":"MAX_TOKENS"}]}"#),
        Reply::json(200, "null"),
        Reply::json(500, r#"{"error":{"code":500,"message":"boom"}}"#),
    ];
    let stub = Stub::start(replies).await;
    let (client, recorded) = gemini(&stub.url);
    let request = grounded_image_request("cat");

    let mut errors = Vec::new();
    for _ in 0..4 {
        errors.push(
            client
                .generate_image(&request, deadline())
                .await
                .unwrap_err(),
        );
    }
    assert!(matches!(errors[0], ImageError::Refused(_)));
    assert!(matches!(errors[1], ImageError::NoImage));
    assert!(matches!(errors[2], ImageError::Invalid(_)));
    assert!(!errors[3].never_sent());

    let obs = recorded.observations().remove(0);
    assert_eq!(
        (obs.billing.image, obs.usage.input, obs.usage.output),
        (
            Some(ImageUsage {
                text_input: 0,
                image_input: 0,
                image_output: Some(0),
            }),
            80,
            40,
        )
    );
}
