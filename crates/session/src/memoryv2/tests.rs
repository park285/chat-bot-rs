mod generator;
mod golden;
mod guard;
mod limits;
mod patching;
mod policy;
mod repository;

use std::sync::{Mutex, PoisonError};

use chatbot_guard::promptguard::{Decision, Source};
use chatbot_provider::ai::{CompletionRequest, CompletionResult, Generation, Generator};
use tokio::time::Instant;

use super::memtypes::{Role, Timestamp, Turn};
use super::{GuardUnavailable, MemoryGuard};

const PATCH_REPLY: &str = r#"{"patch_schema_version":1,"merge_version":1,"segment_summary":"s"}"#;

#[derive(Default)]
struct MarkerGuard {
    calls: Mutex<Vec<String>>,
}

impl MarkerGuard {
    fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl MemoryGuard for MarkerGuard {
    fn check(&self, text: &str, source: Source) -> Result<Decision, GuardUnavailable> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{}:{}", source.as_str(), text.len()));
        if text.contains("FAIL") {
            return Err(GuardUnavailable);
        }
        if text.contains("BLOCK") {
            return Ok(Decision::Block);
        }
        if text.contains("REVIEW") {
            return Ok(Decision::Review);
        }
        Ok(Decision::Allow)
    }
}

fn turn(turn_id: i64, exchange_id: i64, replay: i64) -> Turn {
    Turn {
        turn_id,
        exchange_id,
        role: if turn_id % 2 == 1 {
            Role::User
        } else {
            Role::Assistant
        },
        content: String::new(),
        created_at: Timestamp::default(),
        replay_tokens_est: replay,
        persona: None,
    }
}

type Seen = (CompletionRequest, Instant, Option<String>);

#[derive(Default)]
struct StubGenerator {
    reply: Option<String>,
    seen: Mutex<Option<Seen>>,
}

impl StubGenerator {
    fn replying(reply: &str) -> Self {
        Self {
            reply: Some(reply.to_owned()),
            seen: Mutex::default(),
        }
    }

    fn take(&self) -> Option<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Generator for StubGenerator {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((request.clone(), deadline, operation.map(str::to_owned)));
        let text = self.reply.clone().unwrap_or_else(|| PATCH_REPLY.to_owned());
        Box::pin(async move {
            Ok(CompletionResult {
                text,
                ..CompletionResult::default()
            })
        })
    }
}
