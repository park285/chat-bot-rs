use chatbot_features::types::MessageContext;
use chatbot_features::usage::{Answer, Content, ReplyState};

use super::pipeline::ask;
use super::support::{Build, Fault, Harness, context, locked, metric_line, stored_reply};
use crate::answer::Staging;

fn delivered(harness: &Harness, context: &MessageContext) {
    let staging = Staging {
        reply_text: "reply".to_owned(),
        content: Content::Answer(Box::new(Answer {
            storage_text: "storage".to_owned(),
            model: "model".to_owned(),
            active_session_id: context.active_session_id.clone(),
            ..Answer::default()
        })),
    };
    let mut stored = stored_reply(context, staging);
    stored.state = ReplyState::Delivered;
    locked(&harness.controller.runtime().state).stored = Some(stored);
}

async fn run(harness: &Harness, context: &MessageContext) {
    harness.controller.ask(ask(context, "prompt")).await;
}

fn state(harness: &Harness) -> Option<ReplyState> {
    harness
        .controller
        .runtime()
        .stored()
        .map(|stored| stored.state)
}

#[tokio::test]
async fn missing_idempotency_key_fails_closed_without_appending() {
    let harness = Build::default().harness();
    let mut context = context();
    context.canonical_message_id = "  ".to_owned();
    delivered(&harness, &context);
    run(&harness, &context).await;
    assert_eq!(
        harness.controller.runtime().events(),
        ["load", "usage_failure"]
    );
    assert_eq!(locked(&harness.memory.state).appended.len(), 0);
    assert_eq!(state(&harness), Some(ReplyState::Delivered));
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_bot_session_append_failures_total "
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn deleted_session_keeps_the_reply_pending() {
    let harness = Build::default().harness();
    let context = context();
    delivered(&harness, &context);
    locked(&harness.memory.state)
        .faults
        .insert(Fault::SessionMissing);
    run(&harness, &context).await;
    assert_eq!(
        harness.controller.runtime().events(),
        ["load", "usage_failure"]
    );
    assert_eq!(state(&harness), Some(ReplyState::Delivered));
}

#[tokio::test]
async fn turn_count_failure_retries_with_the_same_key_and_counts_once() {
    let harness = Build::default().harness();
    let context = context();
    delivered(&harness, &context);
    locked(&harness.memory.state).faults.insert(Fault::Count);
    run(&harness, &context).await;
    assert_eq!(state(&harness), Some(ReplyState::Delivered));
    assert_eq!(locked(&harness.memory.state).appended.len(), 0);
    locked(&harness.memory.state).faults.clear();
    run(&harness, &context).await;
    assert_eq!(state(&harness), Some(ReplyState::Finalized));
    let memory = locked(&harness.memory.state);
    let keys: Vec<&str> = memory
        .appended
        .iter()
        .map(|turn| turn.key.as_str())
        .collect();
    assert_eq!(keys, ["message:1"]);
    assert_eq!(memory.applied.len(), 1);
    assert_eq!(memory.turn_count, 1);
}

#[tokio::test]
async fn clear_failure_reports_once_and_a_retry_finishes() {
    let harness = Build::default().harness();
    let context = context();
    delivered(&harness, &context);
    harness.controller.runtime().fail(Fault::Clear);
    run(&harness, &context).await;
    assert_eq!(
        harness.controller.runtime().events(),
        ["load", "clear", "usage_failure"]
    );
    assert_eq!(state(&harness), Some(ReplyState::Delivered));
    locked(&harness.controller.runtime().script).faults.clear();
    run(&harness, &context).await;
    assert_eq!(state(&harness), Some(ReplyState::Finalized));
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.appended.len(), 1);
    assert_eq!(memory.turn_count, 1);
}

#[tokio::test]
async fn finalization_records_the_active_persona_key_on_appended_turns() {
    let harness = Build::default().harness();
    let mut context = context();
    context.persona_id = Some("miku".to_owned());
    delivered(&harness, &context);
    run(&harness, &context).await;
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.appended.len(), 1);
    assert_eq!(memory.appended[0].persona.as_deref(), Some("miku"));
}

#[tokio::test]
async fn finalization_prefers_staged_persona_snapshot_over_changed_context() {
    let harness = Build::default().harness();
    let mut context = context();
    context.persona_id = Some("sosuke".to_owned());
    delivered(&harness, &context);
    if let Some(stored) = locked(&harness.controller.runtime().state).stored.as_mut()
        && let Content::Answer(answer) = &mut stored.reply.content
    {
        answer.persona = "miku".to_owned();
    }
    run(&harness, &context).await;
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.appended.len(), 1);
    assert_eq!(memory.appended[0].persona.as_deref(), Some("miku"));
}
