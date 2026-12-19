mod auth;
mod complete;
mod endpoint;
mod golden;
mod image;
mod seam;

use std::sync::Arc;
use std::time::Duration;

use super::{Client, Credentials, GeminiSettings, Tokens, VertexSettings};
use chatbot_provider::ai::attempt::Policy;
use chatbot_provider::ai::exchange::SharedRecorder;
use chatbot_provider::ai::exchange::fixture::{Recorded, Reply, http, policy};
use chatbot_provider::ai::{CompletionRequest, Message, Role};

const PROJECT: &str = "test-project";
const MODEL: &str = "gemini-test-model";
const ACCESS: &str = "test-access";
const GEMINI_KEY: &str = "test-gemini-key";
const OK_CHUNK: &str = "{\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":1,\"totalTokenCount\":6,\"thoughtsTokenCount\":2,\"promptTokensDetails\":[{\"modality\":\"VIDEO\",\"tokenCount\":30}],\"trafficType\":\"ON_DEMAND_PRIORITY\"},\"modelVersion\":\"served-model\"}";

fn token_reply(expires_in: u64) -> Reply {
    Reply::json(
        200,
        &format!(
            r#"{{"access_token":"{ACCESS}","token_type":"Bearer","expires_in":{expires_in}}}"#
        ),
    )
}

fn account(token_url: &str) -> Credentials {
    let raw = serde_json::json!({
        "type": "authorized_user",
        "client_id": "test-client-id",
        "client_secret": "test-client-secret",
        "refresh_token": "test-refresh-token",
        "token_uri": format!("{token_url}/token"),
    });
    Credentials::from_json(raw.to_string().as_bytes()).expect("authorized user credentials")
}

fn tokens(token_url: &str) -> Arc<Tokens> {
    Arc::new(Tokens::new(account(token_url)))
}

struct Setup<'a> {
    base: &'a str,
    token_url: &'a str,
    attempts: u32,
    hedge: Option<Duration>,
}

fn vertex(setup: &Setup<'_>, tier: &str) -> (Client, Arc<Recorded>) {
    vertex_with_policy(setup, tier, policy(setup.attempts, setup.hedge))
}

fn vertex_with_policy(setup: &Setup<'_>, tier: &str, policy: Policy) -> (Client, Arc<Recorded>) {
    vertex_with_tokens(setup.base, tier, policy, tokens(setup.token_url))
}

fn vertex_with_tokens(
    base: &str,
    tier: &str,
    policy: Policy,
    tokens: Arc<Tokens>,
) -> (Client, Arc<Recorded>) {
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let settings = VertexSettings {
        base_url: base,
        project: PROJECT,
        location: "global",
        model: MODEL,
        thinking_level: "low",
        service_tier: tier,
    };
    let client = Client::vertex(settings, http(), policy, tokens)
        .expect("vertex client")
        .with_recorder(sink);
    (client, recorded)
}

fn gemini(base: &str) -> (Client, Arc<Recorded>) {
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let settings = GeminiSettings {
        base_url: base,
        api_key: GEMINI_KEY,
        model: MODEL,
        thinking_level: "high",
    };
    let client = Client::gemini(settings, http(), policy(1, None))
        .expect("gemini client")
        .with_recorder(sink);
    (client, recorded)
}

fn framed<T: AsRef<str>>(chunks: &[T]) -> String {
    chunks.iter().fold(String::new(), |mut body, chunk| {
        body.push_str("data: ");
        body.push_str(chunk.as_ref());
        body.push_str("\r\n\r\n");
        body
    })
}

fn events(chunks: &[&str]) -> Reply {
    Reply::events(framed(chunks))
}

fn ask(content: &str) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, content)],
        ..CompletionRequest::default()
    }
}
