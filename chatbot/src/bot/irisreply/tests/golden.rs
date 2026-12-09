use crate::bot::artifact::{Format, Request, prepare};
use crate::bot::irisreply::{
    TextReply, artifact_client_request_id, batch_client_request_id, client_request_id,
    draw_image_client_request_id, image_client_request_id, truncated_hash, truncated_log_hash,
};
use crate::bot::types::{ImageReplyCommand, MarkdownReplyCommand, MessageContext};

fn markdown_cmd(markdown: &str, client_request_id: &str) -> MarkdownReplyCommand {
    MarkdownReplyCommand {
        room_id: "100".to_owned(),
        markdown: markdown.to_owned(),
        client_request_id: client_request_id.to_owned(),
        thread_id: String::new(),
        mention: None,
        open_chat: false,
        plaintext: true,
    }
}

#[test]
fn irisreply_client_request_ids_and_hashes_are_stable() {
    let meta = MessageContext {
        canonical_message_id: "msg-42".to_owned(),
        ..MessageContext::default()
    };
    let text_id = client_request_id(&meta, "answer", 0).expect("text id");
    assert_eq!(text_id, "chatbotrs:v1:msg-42:answer:0");
    assert!(image_client_request_id(&meta, b"png").is_some());
    assert!(draw_image_client_request_id(&meta, "draw").is_some());

    let artifact = prepare(&Request {
        format: Format::Txt,
        file_name: "notes.txt",
        language: "",
        content: "hello",
    })
    .expect("artifact");
    let art_id = artifact_client_request_id(&meta, &artifact).expect("artifact id");
    assert!(art_id.starts_with("chatbotrs:") && art_id.contains(":artifact:"));

    let batch = batch_client_request_id(&[
        ImageReplyCommand {
            client_request_id: "id-1".to_owned(),
            ..ImageReplyCommand::default()
        },
        ImageReplyCommand {
            client_request_id: "id-2".to_owned(),
            ..ImageReplyCommand::default()
        },
    ]);
    assert!(batch.is_some());
    assert_eq!(truncated_hash("hello").len(), 32);
    assert_eq!(truncated_log_hash("hello").expect("hash").len(), 32);
}

#[test]
fn markdown_render_splits_standalone_cr_and_bounds_deep_nesting() {
    let reply =
        TextReply::render_markdown(&markdown_cmd("line1\rline2", "chatbotrs:v1:1:answer:0"))
            .expect("render");
    assert!(reply.body().contains("line1\nline2"), "{:?}", reply.body());

    let deep_emphasis = format!("{}x{}", "*".repeat(150), "*".repeat(150));
    let reply = TextReply::render_markdown(&markdown_cmd(&deep_emphasis, "")).expect("emphasis");
    assert!(reply.body().len() <= deep_emphasis.len() + 16);

    let deep_quotes = format!("{}leaf", "> ".repeat(90));
    let reply = TextReply::render_markdown(&markdown_cmd(&deep_quotes, "")).expect("quotes");
    assert!(reply.body().len() <= deep_quotes.len() + 16);
}
