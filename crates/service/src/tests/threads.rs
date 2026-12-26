use chatbot_features::types::IncomingMessage;
use chatbot_inbox::Outcome;
use iris_client::webhook::decode_message;
use serde::Deserialize;

use super::fixture::{Fixture, IMAGE_MODEL, Setup};
use super::recovery::{assert_value, run};

const VECTORS: &str = include_str!("testdata/thread_reference_vectors.json");
const ROOT_QUESTION: &str = "타임라인 정리";
const FOLLOW_UP_QUESTION: &str = "전체곡 타임라인";
const REFUSED: &str = "chat_bot_thread_reference_refused_total";
const SESSION_FALLBACK: &str = "chat_bot_thread_reference_session_fallback_total";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Reference {
    Text,
    Image,
    None,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Vector {
    name: String,
    reference: Reference,
    root_payload_json: Option<String>,
    follow_up_payload_json: String,
}

fn vectors() -> Vec<Vector> {
    serde_json::from_str(VECTORS).expect("thread reference vectors")
}

fn vector(name: &str) -> Vector {
    vectors()
        .into_iter()
        .find(|vector| vector.name == name)
        .unwrap_or_else(|| panic!("missing vector {name}"))
}

fn received(payload: &str) -> IncomingMessage {
    let body = tokio_util::bytes::Bytes::copy_from_slice(payload.as_bytes());
    let message = decode_message(&body).expect("webhook payload");
    let mut incoming = crate::incoming::incoming_message(&message);
    incoming
        .canonical_message_id
        .clone_from(&incoming.message_id);
    incoming
}

async fn started() -> Fixture {
    Fixture::start(Setup::default()).await
}

fn refusal() -> String {
    super::catalog().get("bot.errors.thread_reference_unavailable", &[])
}

fn last_prompt(fixture: &Fixture) -> String {
    let request = fixture.requests().pop().expect("generation request");
    request
        .messages
        .last()
        .expect("question message")
        .content
        .clone()
}

#[tokio::test]
async fn iris_thread_references_reach_the_model_without_an_earlier_session() {
    let vectors = vectors();
    assert_eq!(vectors.len(), 24);
    for vector in vectors {
        let name = &vector.name;
        let fixture = started().await;
        let follow_up = received(&vector.follow_up_payload_json);
        let refused = vector.reference == Reference::None && follow_up.message_type == "1";
        assert_eq!(run(&fixture, follow_up).await, Outcome::Success, "{name}");
        if refused {
            assert_eq!(fixture.requests().len(), 0, "{name}");
            assert_eq!(fixture.bodies(), [refusal()], "{name}");
        } else {
            assert_eq!(fixture.requests().len(), 1, "{name}");
            assert!(!fixture.bodies().contains(&refusal()), "{name}");
            let prompt = last_prompt(&fixture);
            assert!(prompt.contains(FOLLOW_UP_QUESTION), "{name}");
            assert_eq!(
                prompt.contains(ROOT_QUESTION),
                vector.reference == Reference::Text,
                "{name}"
            );
        }
        let request = fixture.requests().pop();
        let images = request
            .filter(|request| request.model.as_deref() == Some(IMAGE_MODEL))
            .map_or(0, |request| request.input_images.len());
        assert_eq!(
            images,
            usize::from(vector.reference == Reference::Image),
            "{name}"
        );
        assert_eq!(
            super::counter(&fixture.metrics, REFUSED),
            u64::from(refused),
            "{name}"
        );
        assert_eq!(
            super::counter(&fixture.metrics, SESSION_FALLBACK),
            0,
            "{name}"
        );
        fixture.close().await;
    }
}

#[tokio::test]
async fn a_question_and_its_thread_follow_up_share_one_session() {
    for vector in vectors() {
        let follow_up = received(&vector.follow_up_payload_json);
        let Some(root) = vector
            .root_payload_json
            .as_deref()
            .filter(|_| vector.reference == Reference::Text && !follow_up.thread_id.is_empty())
        else {
            continue;
        };
        let name = &vector.name;
        let fixture = started().await;
        assert_eq!(
            run(&fixture, received(root)).await,
            Outcome::Success,
            "{name}"
        );
        assert_eq!(run(&fixture, follow_up).await, Outcome::Success, "{name}");
        assert_eq!(fixture.requests().len(), 2, "{name}");
        assert!(!fixture.bodies().contains(&refusal()), "{name}");
        assert_value(&fixture, "SELECT count(*) FROM session_metadata", 1).await;
        assert_value(&fixture, "SELECT turn_count FROM session_metadata", 2).await;
        fixture.close().await;
    }
}

#[tokio::test]
async fn a_failed_session_lookup_is_not_reported_as_a_missing_session() {
    let vector = vector("multi_chat_reply_root_thread_text");
    let root = vector.root_payload_json.expect("root question");
    let unsourced = IncomingMessage {
        attachment: String::new(),
        ..received(&vector.follow_up_payload_json)
    };
    let fixture = started().await;
    assert_eq!(run(&fixture, received(&root)).await, Outcome::Success);
    fixture
        .state
        .exec(
            "ALTER TABLE session_thread_bindings RENAME TO unavailable_bindings",
            vec![],
        )
        .await
        .expect("break session lookup");
    run(&fixture, unsourced).await;
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(
        fixture.bodies().last(),
        Some(&super::catalog().get("bot.errors.generation_failed", &[]))
    );
    assert_eq!(super::counter(&fixture.metrics, REFUSED), 0);
    assert_eq!(super::counter(&fixture.metrics, SESSION_FALLBACK), 0);
    fixture.close().await;
}

#[tokio::test]
async fn a_missing_source_is_answered_only_from_the_askers_own_thread_session() {
    let vector = vector("multi_chat_reply_root_thread_text");
    let root = vector.root_payload_json.expect("root question");
    let follow_up = received(&vector.follow_up_payload_json);
    for attachment in [
        "",
        "{}",
        r#"{"src_type":"1","srcLogId":"9041"}"#,
        r#"{"src_type":"1","srcLogId":"9040","src_message":"다른 메시지"}"#,
    ] {
        let unsourced = IncomingMessage {
            attachment: attachment.to_owned(),
            ..follow_up.clone()
        };
        let fixture = started().await;
        assert_eq!(run(&fixture, received(&root)).await, Outcome::Success);

        let stranger = IncomingMessage {
            user_id: "8888".to_owned(),
            message_id: "stranger".to_owned(),
            canonical_message_id: "stranger".to_owned(),
            ..unsourced.clone()
        };
        assert_eq!(run(&fixture, stranger).await, Outcome::Success);
        assert_eq!(fixture.requests().len(), 1, "{attachment}");
        assert_eq!(fixture.bodies().last(), Some(&refusal()), "{attachment}");
        assert_eq!(super::counter(&fixture.metrics, REFUSED), 1);

        assert_eq!(run(&fixture, unsourced).await, Outcome::Success);
        assert_eq!(fixture.requests().len(), 2, "{attachment}");
        let prompt = last_prompt(&fixture);
        assert!(prompt.contains(FOLLOW_UP_QUESTION), "{attachment}");
        assert!(!prompt.contains("다른 메시지"), "{attachment}");
        assert_eq!(super::counter(&fixture.metrics, REFUSED), 1);
        assert_eq!(super::counter(&fixture.metrics, SESSION_FALLBACK), 1);
        assert_value(&fixture, "SELECT count(*) FROM session_metadata", 1).await;
        assert_value(&fixture, "SELECT turn_count FROM session_metadata", 2).await;
        fixture.close().await;
    }
}
