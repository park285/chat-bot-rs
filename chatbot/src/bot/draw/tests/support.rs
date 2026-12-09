use std::sync::Arc;
use std::time::Duration;

use crate::bot::draw::creator::{Creator, ImageSettings};
use crate::openaicompat::Provider;
use crate::openaicompat::tests::support::{Fixture, Reply, Server, events, policy, stream};
use crate::vertexai::ImageThinkingLevel;

pub const IMAGE_B64: &str = "aGVsbG8=";

pub fn settings() -> ImageSettings {
    ImageSettings {
        model: "gpt-test".to_owned(),
        edit_model: "gpt-image-2".to_owned(),
        size: "1024x1536".to_owned(),
        aspect_ratio: String::new(),
        thinking_level: ImageThinkingLevel::Medium,
        quality: "high".to_owned(),
        moderation: "low".to_owned(),
        grounding_timeout: Duration::from_secs(5),
    }
}

pub async fn fixture(attempts: u32, replies: Vec<Reply>) -> (Server, Creator) {
    let Fixture { server, client, .. } =
        Fixture::new(Provider::OpenAiResponses, policy(attempts, None), replies).await;
    let client = Arc::new(client);
    let creator = Creator::new(Arc::clone(&client), client, settings()).expect("creator");
    (server, creator)
}

pub fn grounding_reply(searches: usize, brief: &str) -> Reply {
    let search = r#"{"type":"web_search_call","status":"completed","action":{"type":"search","query":"q"}},"#;
    let text = serde_json::to_string(brief).expect("brief text");
    let completed = format!(
        r#"{{"type":"response.completed","response":{{"model":"gpt-test","status":"completed","output":[{}{{"type":"message","status":"completed","role":"assistant","content":[{{"type":"output_text","text":{text}}}]}}]}}}}"#,
        search.repeat(searches)
    );
    Reply::Full(stream(&events(&[("response.completed", &completed)])))
}

pub fn image_reply() -> Reply {
    let done = format!(
        r#"{{"type":"response.output_item.done","item":{{"type":"image_generation_call","status":"completed","result":"{IMAGE_B64}"}}}}"#
    );
    let completed = format!(
        r#"{{"type":"response.completed","response":{{"id":"r","status":"completed","model":"gpt-test","output":[{{"type":"image_generation_call","status":"completed","result":"{IMAGE_B64}"}}]}}}}"#
    );
    Reply::Full(stream(&events(&[
        ("response.output_item.done", &done),
        ("response.completed", &completed),
    ])))
}

pub fn edit_reply() -> Reply {
    let completed = format!(r#"{{"type":"image_edit.completed","b64_json":"{IMAGE_B64}"}}"#);
    Reply::Full(stream(&events(&[("image_edit.completed", &completed)])))
}

pub const BRIEF: &str =
    r#"{"visual_facts":["  violet face  ","round <b>eyes</b>"],"uncertainties":["hair length"]}"#;

pub fn empty_image_reply() -> Reply {
    let completed = r#"{"type":"response.completed","response":{"id":"r","status":"completed","model":"gpt-test","output":[]}}"#;
    Reply::Full(stream(&events(&[("response.completed", completed)])))
}
