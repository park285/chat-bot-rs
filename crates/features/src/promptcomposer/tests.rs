mod layout;
mod regression;
mod screen;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_guard::promptguard::{BlockingGuard, EvaluationEvent, OnEvaluation};
use chatbot_provider::ai::Message;
use chatbot_session::memoryv2::memtypes::{Role, Timestamp};
use chatbot_session::prompt::Store;
use chatbot_session::{Session, Turn};
use chatbot_state::testsupport::guard;

use super::Composer;

const PROMPTS: &str = r#"
bot:
  system: "system"
  final_output_rules: "final output rules"
  structured:
    system: "structured system"
    developer: "structured developer shared"
    time_context: "structured time context {currentTime}"
    developer_guidance:
      context: "structured developer context"
      constraints: "structured developer constraints"
"#;

const PERSONAS: &str = r#"
persona:
  default:
    anchor: "\n default persona identity \n"
  sosuke:
    anchor: "sosuke identity"
  miku:
    anchor: "miku identity"
  mesugaki:
    anchor: "mesugaki identity"
"#;

const SKILL: &str = "Installed skills\n\n## Skill: hololive\nDescription: Hololive lookup\nInstructions:\nUse verified Hololive sources.";

const JULY_19_0809_KST: u64 = 1_784_416_140;

type Events = Arc<Mutex<Vec<EvaluationEvent>>>;

fn fixed_clock() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(JULY_19_0809_KST)
}

fn composer_with(guard: BlockingGuard, skill: &str) -> Composer {
    let prompts = Arc::new(Store::from_yaml(PROMPTS).expect("prompts"));
    let personas = Store::from_yaml(PERSONAS).expect("personas");
    Composer::new(prompts, &personas, skill, guard)
        .expect("composer")
        .with_clock(fixed_clock)
}

fn composer(skill: &str) -> Composer {
    composer_with(guard(true, None), skill)
}

fn recording_guard() -> (BlockingGuard, Events) {
    let events = Events::default();
    let recorder = Arc::clone(&events);
    let callback: OnEvaluation = Arc::new(move |event| {
        let mut events = recorder.lock().unwrap_or_else(PoisonError::into_inner);
        events.push(event.clone());
    });
    (guard(true, Some(callback)), events)
}

fn recorded(events: &Events) -> Vec<EvaluationEvent> {
    events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn session(summary: &str, turns: &[(Role, &str)]) -> Session {
    Session {
        revision: chatbot_session::SessionRevision::default(),
        summary: summary.to_owned(),
        turns: turns
            .iter()
            .map(|(role, content)| Turn {
                role: *role,
                content: (*content).to_owned(),
                created_at: Timestamp::from(UNIX_EPOCH),
                persona: None,
            })
            .collect(),
    }
}

fn breakpoints(messages: &[Message]) -> Vec<usize> {
    messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.cache_breakpoint)
        .map(|(index, _)| index)
        .collect()
}
