use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use chatbot_features::persona::PersonaId;
use chatbot_features::promptcomposer::Composer;
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, http, policy};
use chatbot_provider::ai::{CompletionRequest, Message};
use chatbot_provider::claude::{Client, Settings};
use chatbot_state::prompt::Store;
use chatbot_state::session::memoryv2::memtypes::{Role, Timestamp};
use chatbot_state::session::{Session, Turn};
use chatbot_state::testsupport::guard;
use serde_json::Value;
use tokio::time::Instant;

const SKILL: &str = "Installed skills\n\n## Skill: probe\nDescription: probe lookup";

fn turn(role: Role, content: &str) -> Turn {
    Turn {
        role,
        content: content.to_owned(),
        created_at: Timestamp::from(UNIX_EPOCH),
        persona: None,
    }
}

fn cached(blocks: &Value) -> usize {
    blocks.as_array().map_or(0, |blocks| {
        blocks
            .iter()
            .filter(|block| block.get("cache_control").is_some())
            .count()
    })
}

async fn sent_body(messages: Vec<Message>) -> Value {
    let stub = Stub::start(vec![Reply::json(400, "{}")]).await;
    let client = Client::new(
        Settings {
            base_url: &stub.url,
            api_key: "test-key",
            workspace_id: "",
            model: "claude-test-model",
            effort: "",
        },
        http(),
        policy(1, None),
    )
    .expect("client");
    client
        .complete(
            &CompletionRequest {
                messages,
                ..CompletionRequest::default()
            },
            Instant::now() + Duration::from_secs(5),
            None,
        )
        .await
        .expect_err("stub rejects the request");
    stub.captured()[0].json()
}

#[tokio::test]
async fn composed_prompts_stay_within_the_cache_breakpoint_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../configs");
    let prompts = Store::from_path(&root.join("prompts.ko.yml")).expect("prompts");
    let personas = Store::from_path(&root.join("personas.yml")).expect("personas");
    let composer =
        Composer::new(Arc::new(prompts), &personas, SKILL, guard(true, None)).expect("composer");
    let history = Session {
        revision: chatbot_state::session::SessionRevision::default(),
        summary: "earlier summary".to_owned(),
        turns: vec![
            turn(Role::User, "first question"),
            turn(Role::Assistant, "first answer"),
        ],
    };
    for persona in PersonaId::ALL {
        let messages = composer
            .compose(persona, &history, "current question")
            .await
            .expect("compose");
        let body = sent_body(messages).await;
        let turns: usize = body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .map(|message| cached(&message["content"]))
            .sum();
        assert_eq!((cached(&body["system"]), turns), (3, 1), "{persona:?}");
    }
}
