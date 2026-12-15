use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::super::request::{Effort, build, generation_body};
use super::MODEL;
use crate::ai::CompletionRequest;
use crate::bot::persona::PersonaId;
use crate::bot::promptcomposer::Composer;
use crate::prompt::Store;
use crate::session::memoryv2::memtypes::{Role, Timestamp};
use crate::session::{Session, Turn};
use crate::tests::support::guard;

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

#[tokio::test]
async fn composed_prompts_stay_within_the_cache_breakpoint_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../configs");
    let prompts = Store::from_path(&root.join("prompts.ko.yml")).expect("prompts");
    let personas = Store::from_path(&root.join("personas.yml")).expect("personas");
    let composer =
        Composer::new(Arc::new(prompts), &personas, SKILL, guard(true, None)).expect("composer");
    let history = Session {
        revision: crate::session::SessionRevision::default(),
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
        let request = CompletionRequest {
            messages,
            ..CompletionRequest::default()
        };
        let params = build(&request, MODEL, Effort::Unset).expect("build");
        let body: Value = serde_json::from_str(&generation_body(&params)).expect("body");
        let turns: usize = body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .map(|message| cached(&message["content"]))
            .sum();
        assert_eq!((cached(&body["system"]), turns), (3, 1), "{persona:?}");
    }
}
