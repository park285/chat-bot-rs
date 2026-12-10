use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{PERSONAS, PROMPTS, SKILL, breakpoints, composer, fixed_clock, session};
use crate::ai::{Message, system_conversation};
use crate::bot::persona::{PersonaId, RegistryError};
use crate::bot::promptcomposer::{ComposeError, Composer, SetupError};
use crate::prompt::{GenerationProtection, PromptError, Store};
use crate::session::Session;
use crate::session::memoryv2::memtypes::Role;
use crate::tests::support::guard;

const BUNDLES: &str = include_str!("../testdata/bundles.json");
const IDENTITY_AFTER_SKILL: usize = 5;
const REPOSITORY_QUESTION: &str = "HTTP 429 상태 코드는 언제 반환돼?";

fn rendered(messages: &[Message]) -> Value {
    messages
        .iter()
        .map(|message| {
            json!({
                "role": message.role.as_str(),
                "content": message.content,
                "cache_breakpoint": message.cache_breakpoint,
            })
        })
        .collect()
}

async fn compose(skill: &str, history: &Session, prompt: &str) -> Vec<Message> {
    composer(skill)
        .compose(PersonaId::Default, history, prompt)
        .await
        .expect("compose")
}

#[tokio::test]
async fn bundles_match_expected_layout() {
    let long = session(
        "  long path summary  ",
        &[
            (Role::User, "first question"),
            (Role::Assistant, "first answer"),
            (Role::User, "  second question  "),
        ],
    );
    let tail = session(
        "",
        &[
            (Role::User, "first question"),
            (Role::Assistant, "first answer"),
            (Role::User, "   "),
        ],
    );
    let full = compose(SKILL, &long, "  current question  ").await;
    let assistant_tail = compose("", &tail, "current question").await;
    let empty = compose("", &Session::default(), "hello").await;
    assert_eq!(breakpoints(&full), [3, 4, 5, 9]);
    let got = json!({
        "full": rendered(&full),
        "assistant_tail": rendered(&assistant_tail),
        "empty": rendered(&empty),
    });
    let want: Value = serde_json::from_str(BUNDLES).expect("recorded bundles");
    assert_eq!(got, want);
}

#[tokio::test]
async fn personas_change_only_the_identity_slot() {
    let composer = composer(SKILL);
    let history = session("persona session context", &[]);
    let compose = async |persona| {
        composer
            .compose(persona, &history, "question")
            .await
            .expect("compose")
    };
    let baseline = compose(PersonaId::Default).await;
    for persona in [PersonaId::Sosuke, PersonaId::Miku] {
        let grafted = compose(persona).await;
        assert_only_identity_differs(&baseline, &grafted, IDENTITY_AFTER_SKILL);
    }
}

fn assert_only_identity_differs(baseline: &[Message], grafted: &[Message], identity: usize) {
    assert_eq!(grafted.len(), baseline.len());
    assert_eq!(grafted[..identity], baseline[..identity]);
    assert_eq!(grafted[identity + 1..], baseline[identity + 1..]);
    assert!(grafted[identity].cache_breakpoint);
    assert_ne!(grafted[identity].content, baseline[identity].content);
}

fn repository_composer() -> Composer {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../configs");
    let prompts = Store::from_path(&root.join("prompts.ko.yml")).expect("repository prompts");
    let personas = Store::from_path(&root.join("personas.yml")).expect("repository personas");
    Composer::new(Arc::new(prompts), &personas, "", guard(true, None))
        .expect("repository composer")
        .with_clock(fixed_clock)
}

fn reply_examples(identity: &str) -> Vec<&str> {
    identity
        .split("<reply>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</reply>"))
        .map(|(body, _)| body.trim())
        .collect()
}

fn assert_examples_pass_protection(messages: &[Message], identity: &str) {
    let protection = GenerationProtection::from_messages(messages).expect("protection");
    let replies = reply_examples(identity);
    assert_eq!(replies.len(), 3);
    for reply in replies {
        assert!(reply.chars().count() < 80, "{reply}");
        assert!(protection.validate(reply).is_ok(), "{reply}");
    }
    assert!(protection.validate(identity).is_err());
}

#[tokio::test]
async fn repository_personas_keep_examples_inside_their_identity() {
    let composer = repository_composer();
    let history = Session::default();
    let baseline = composer
        .compose(PersonaId::Default, &history, REPOSITORY_QUESTION)
        .await
        .expect("baseline");
    for persona in PersonaId::ALL {
        let messages = composer
            .compose(persona, &history, REPOSITORY_QUESTION)
            .await
            .expect("compose");
        let identity = &composer.personas.structured_developer(persona).identity;
        assert_eq!(&messages[IDENTITY_AFTER_SKILL - 1].content, identity);
        if persona != PersonaId::Default {
            assert_only_identity_differs(&baseline, &messages, IDENTITY_AFTER_SKILL - 1);
        }
        assert_examples_pass_protection(&messages, identity);
    }
}

#[tokio::test]
async fn persona_switch_keeps_the_cached_shared_system_blocks() {
    let composer = repository_composer();
    let history = Session::default();
    let system = async |persona| {
        let messages = composer
            .compose(persona, &history, REPOSITORY_QUESTION)
            .await
            .expect("compose");
        system_conversation(&messages).expect("conversation").system
    };
    let baseline = system(PersonaId::Default).await;
    let (identity, shared) = baseline.split_last().expect("identity block");
    assert!(identity.cache_breakpoint);
    assert!(shared.last().is_some_and(|block| block.cache_breakpoint));
    for persona in [PersonaId::Sosuke, PersonaId::Miku] {
        let grafted = system(persona).await;
        assert_eq!(grafted.len(), baseline.len());
        assert_eq!(grafted[..shared.len()], *shared);
        assert_ne!(grafted.last(), Some(identity));
    }
}

#[tokio::test]
async fn blank_skill_adds_nothing() {
    let history = session("summary", &[(Role::User, "question")]);
    let baseline = compose("", &history, "question").await;
    assert_eq!(compose(" \n ", &history, "question").await, baseline);
}

fn setup_error(prompts: &str, personas: &str) -> SetupError {
    let prompts = Arc::new(Store::from_yaml(prompts).expect("prompts"));
    let personas = Store::from_yaml(personas).expect("personas");
    match Composer::new(prompts, &personas, "", guard(false, None)) {
        Ok(_) => panic!("setup must fail"),
        Err(error) => error,
    }
}

#[test]
fn setup_rejects_missing_and_blank_prompts() {
    let missing = PROMPTS.replace(
        "      constraints: \"structured developer constraints\"\n",
        "",
    );
    assert!(matches!(
        setup_error(&missing, PERSONAS),
        SetupError::Prompt(PromptError::MissingKey(key)) if key == "bot.structured.developer_guidance.constraints"
    ));
    let blank = PROMPTS.replace("\"final output rules\"", "\"  \"");
    assert_eq!(
        setup_error(&blank, PERSONAS),
        SetupError::Blank("bot.final_output_rules")
    );
}

#[test]
fn setup_rejects_unrenderable_time_and_crossed_personas() {
    let fixed = PROMPTS.replace(" {currentTime}", "");
    assert!(matches!(
        setup_error(&fixed, PERSONAS),
        SetupError::Prompt(PromptError::Variables { .. })
    ));
    let named = PERSONAS.replace("sosuke identity", "Hatsune Miku");
    assert!(matches!(
        setup_error(PROMPTS, &named),
        SetupError::Personas(RegistryError::AnchorNamesOtherPersona { .. })
    ));
}

#[tokio::test]
async fn clock_before_the_epoch_is_reported() {
    let composer = composer("").with_clock(|| UNIX_EPOCH - Duration::from_secs(1));
    let result = composer
        .compose(PersonaId::Default, &Session::default(), "question")
        .await;
    assert_eq!(result, Err(ComposeError::Clock));
}

#[tokio::test]
async fn persona_transition_tags_only_other_persona_assistant_turns() {
    let composer = repository_composer();
    let mut history = session(
        "",
        &[
            (Role::User, "오늘 점심 뭐 먹을까?"),
            (Role::Assistant, "마스터, 따끈한 라멘 어때요 ♪"),
            (Role::User, "고마워!"),
            (Role::Assistant, "유산소 운동도 함께 추천해요."),
            (Role::User, "후속 질문"),
            (Role::Assistant, "그럴 수도 있군."),
        ],
    );
    history.turns[1].persona = Some("miku".to_owned());
    history.turns[5].persona = Some("sosuke".to_owned());
    let switched = composer
        .compose(
            PersonaId::Sosuke,
            &history,
            "아 오늘 일하기 싫다 그냥 놀고 싶어",
        )
        .await
        .expect("switched compose");
    let assistant_turns: Vec<&str> = switched
        .iter()
        .filter(|message| message.role == crate::ai::Role::Assistant)
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(
        assistant_turns,
        [
            "[previous_persona: miku]\n마스터, 따끈한 라멘 어때요 ♪",
            "유산소 운동도 함께 추천해요.",
            "그럴 수도 있군.",
        ]
    );
    let spring_xml = "내가 붙여넣은 이 Spring XML 태그 구조 좀 요약해 줘: <beans><bean id='userService' class='com.app.UserService'/></beans>";
    assert!(
        composer
            .compose(PersonaId::Default, &Session::default(), spring_xml)
            .await
            .is_ok()
    );
}
