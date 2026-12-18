use std::fs::File;
use std::io::{Read, Seek};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::analytics::Provider;
use chatbot_platform::digest::log_ref;
use chatbot_provider::ai::attempt::{self, Label, Policy};
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Generation, GenerationError, Generator, StatusError,
    TokenUsage,
};
use serde_json::Value;
use tokio::time::Instant;

use super::{Checkpoint, FakeGenerator, QUESTION, ReplyState, Stack, ask};

struct TwoAttempts {
    inner: Arc<FakeGenerator>,
    hedge: bool,
}

impl Generator for TwoAttempts {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            let policy = Policy {
                max_attempts: NonZeroU32::new(2).expect("two attempts"),
                header_timeout: Duration::from_secs(5),
                hedge_after: self.hedge.then_some(Duration::from_millis(10)),
                observer: None,
            };
            let label = Label {
                provider: Provider::Vertex,
                operation: "answer",
            };
            let mut first = true;
            attempt::run(policy, deadline, label, |probe| {
                provider_attempt(probe, std::mem::take(&mut first), self.hedge)
            })
            .await
            .expect("one winner");
            let mut answer = self.inner.generate(request, deadline, operation).await?;
            answer.usage = TokenUsage {
                input: 7,
                output: 3,
                total: 10,
                ..TokenUsage::default()
            };
            Ok(answer)
        })
    }
}

async fn provider_attempt(
    probe: attempt::Probe,
    initial: bool,
    hedge: bool,
) -> Result<(), GenerationError> {
    if initial && hedge {
        std::future::pending::<()>().await;
    }
    if initial {
        probe.headers(503);
        return Err(GenerationError::new(
            CompletionResult::default(),
            StatusError::new("answer", 503),
        ));
    }
    probe.headers(200);
    probe.first_event();
    Ok(())
}

fn capture() -> (File, tracing::subscriber::DefaultGuard) {
    let file = tempfile::tempfile().expect("temporary log");
    let config = logging::Config {
        dir: None,
        level: logging::LogLevel::Info,
        file: String::new(),
        max_size_mb: 1,
        max_backups: 1,
        max_age_days: 1,
        compress: false,
        policy: logging::Policy {
            privacy_keys: &["room", "thread_id", "session_thread_id"],
            dotted_groups: false,
        },
    };
    let (subscriber, _guard) = logging::Builder::new(&config)
        .stdout(file.try_clone().expect("log output"))
        .build()
        .expect("JSON logging");
    (file, tracing::subscriber::set_default(subscriber))
}

fn events(mut file: File, id: &str) -> Vec<Value> {
    file.rewind().expect("rewind logs");
    let mut body = String::new();
    file.read_to_string(&mut body).expect("logs");
    assert!(!body.contains(id));
    assert!(!body.contains(QUESTION));
    assert!(!body.contains("default answer"));
    let reference = log_ref(id);
    body.lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("JSON event"))
        .filter(|event| event["question_ref"] == reference)
        .collect()
}

async fn check_ledger(stack: &Stack, reply: ReplyState, state: &str) {
    let id = stack.context.canonical_message_id.clone();
    let repo = &stack.controller.runtime().repo;
    let stored = repo.load_reply(&id).await.expect("load").expect("stored");
    assert_eq!(stored.state, reply);
    let ledger = stack
        .state
        .db
        .read(move |connection| {
            connection.query_row(
                "SELECT state, token_count FROM ai_usage_ledger WHERE canonical_message_id = ?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            ).map_err(|error| super::usage::Error::Sql("read committed usage", error))
        })
        .await
        .expect("usage");
    assert_eq!(ledger, (state.to_owned(), 10));
}

async fn interrupted_stack(hedge: bool) -> Stack {
    let mut stack = Stack::open().await;
    stack.controller.parts.generator = Arc::new(TwoAttempts {
        inner: Arc::clone(&stack.generator),
        hedge,
    });
    stack.state.exec(
        "CREATE TRIGGER fail_settlement BEFORE UPDATE ON ai_usage_ledger BEGIN SELECT RAISE(ABORT, 'test settlement'); END",
        vec![],
    ).await.expect("interrupt usage settlement");
    stack
}

async fn interrupt_settlement(stack: &Stack) {
    stack.controller.ask(ask(&stack.context, QUESTION)).await;
    check_ledger(stack, ReplyState::Staged, "pending").await;
    stack
        .state
        .exec("DROP TRIGGER fail_settlement", vec![])
        .await
        .expect("restore settlement");
}

async fn run_case(hedge: bool) -> Vec<Value> {
    let stack = interrupted_stack(hedge).await;
    let (file, _log) = capture();
    interrupt_settlement(&stack).await;
    stack.controller.ask(ask(&stack.context, QUESTION)).await;
    stack.verify(Checkpoint::Mark).await;
    check_ledger(&stack, ReplyState::Finalized, "delivered").await;
    let lines = events(file, &stack.context.canonical_message_id);
    stack.state.close().await;
    lines
}

#[tokio::test]
async fn retries_and_hedges_share_the_question_reference_across_settlement_recovery() {
    for hedge in [false, true] {
        let lines = Box::pin(run_case(hedge)).await;
        let attempts: Vec<_> = lines
            .iter()
            .filter(|line| line["msg"] == "llm_attempt")
            .collect();
        assert_eq!(attempts.len(), 2);
        assert!(
            attempts
                .iter()
                .any(|line| line["hedge"] == hedge && line["outcome"] == "succeeded")
        );
        let stages: Vec<_> = lines
            .iter()
            .filter_map(|line| line["stage"].as_str())
            .collect();
        for stage in [
            "generation_succeeded",
            "delivery_record_unconfirmed",
            "reply_sent",
            "session_applied",
            "reply_finalized",
        ] {
            assert_eq!(
                stages.iter().filter(|&&value| value == stage).count(),
                1,
                "{stage}"
            );
        }
        let outcomes: Vec<_> = lines
            .iter()
            .filter(|line| line["stage"] == "iris_confirmed")
            .map(|line| &line["delivery_outcome"])
            .collect();
        assert_eq!(outcomes, ["fresh", "duplicate"]);
    }
}
