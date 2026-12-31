use std::assert_matches;
use std::future::Future;
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::{Arc, Mutex};

use chatbot_platform::errorchain::Chain;
use iris_client::{RoomEventRecord, RoomEventsQuery};
use reqwest::dns::{Name, Resolve, Resolving};
use serde_json::{Value, json};

use crate::longtext::download::attachment_url;
use crate::longtext::payload::Attachment;
use reqwest::redirect::Policy;

use crate::FetchError;
use crate::ImageDownloader;
use crate::longtext::{EventReader, LongTextError, RESOLVE_TIMEOUT, Resolver, is_candidate};
use chatbot_features::types::IncomingMessage;

type Mutation = fn(&mut IncomingMessage, &mut Stub, &mut Value);

#[derive(Default)]
struct Stub {
    event: RoomEventRecord,
    fail: bool,
    hang: bool,
    queries: Mutex<Vec<RoomEventsQuery>>,
}

impl EventReader for Stub {
    async fn room_events(
        &self,
        query: &RoomEventsQuery,
    ) -> Result<Vec<RoomEventRecord>, FetchError> {
        self.queries.lock().expect("queries").push(query.clone());
        if self.hang {
            std::future::pending::<()>().await;
        }
        if self.fail {
            return Err("unavailable".into());
        }
        Ok(vec![self.event.clone()])
    }
}

fn fixture() -> (IncomingMessage, Stub, Value) {
    let message = IncomingMessage {
        room_id: "1".to_owned(),
        user_id: "7".to_owned(),
        message_type: "1".to_owned(),
        chat_log_id: "log-100".to_owned(),
        text: format!("!질문 {}", "가".repeat(3995)),
        source_log_id: Some(100),
        raw_source_log_id: Some(50),
        source_generation_id: Some(3),
        ..IncomingMessage::default()
    };
    let payload = json!({
        "sourceLogId": 100,
        "rawSourceLogId": 50,
        "sourceGenerationId": 3,
        "chatLogId": "log-100",
        "text": message.text,
        "type": "1",
        "attachment": r#"{"sd":true,"s":48945,"k":"private-key","path":"/test/long.txt"}"#,
    });
    let mut event = RoomEventRecord::default();
    event.id = 100;
    event.chat_id = 1;
    event.user_id = 7;
    event.event_type = "1".to_owned();
    let stub = Stub {
        event,
        ..Stub::default()
    };
    (message, stub, payload)
}

fn resolver(mut stub: Stub, payload: &Value) -> Resolver<Stub> {
    stub.event.payload = payload.to_string();
    Resolver {
        events: stub,
        client: ImageDownloader::test_client(Policy::none()).expect("client"),
    }
}

fn resolve_blocking<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("runtime")
        .block_on(future)
}

#[tokio::test]
async fn sliced_sources_bind_to_the_owned_event_and_attachment_url() {
    let (message, stub, mut payload) = fixture();
    payload["attachment"] = json!(r#"{"sd":true,"s":131072,"path":"/test/long.txt"}"#);
    let resolver = resolver(stub, &payload);
    let deadline = tokio::time::Instant::now() + RESOLVE_TIMEOUT;
    let metadata = resolver
        .sliced_attachment(&message, deadline)
        .await
        .expect("bound source")
        .expect("sliced attachment");
    assert_eq!(
        metadata,
        Attachment {
            sliced: true,
            path: "/test/long.txt".to_owned(),
            size: 131_072,
        }
    );
    assert_eq!(
        attachment_url(&metadata).expect("attachment url"),
        "https://dn-m.talk.kakao.com/test/long.txt"
    );
    let queries = resolver.events.queries.lock().expect("queries").clone();
    let expected = RoomEventsQuery {
        chat_id: 1,
        user_id: Some(7),
        limit: NonZeroU32::new(1),
        before: NonZeroU64::new(101),
        descending: true,
        ..RoomEventsQuery::default()
    };
    assert_eq!(queries, [expected]);
}

#[tokio::test]
async fn unbound_sources_are_rejected_before_download() {
    let mutations: [(&str, Mutation); 8] = [
        ("room", |_, s, _| s.event.chat_id = 2),
        ("user", |_, s, _| s.event.user_id = 8),
        ("event", |_, s, _| s.event.id = 99),
        ("generation", |_, _, p| p["sourceGenerationId"] = json!(4)),
        ("raw source", |_, _, p| p["rawSourceLogId"] = json!(51)),
        ("chat log", |_, _, p| p["chatLogId"] = json!("other")),
        ("preview", |_, _, p| p["text"] = json!("different")),
        ("missing identity", |m, _, _| m.source_generation_id = None),
    ];
    for (name, mutate) in mutations {
        let (mut message, mut stub, mut payload) = fixture();
        mutate(&mut message, &mut stub, &mut payload);
        let result = resolver(stub, &payload).resolve(&message).await;
        assert_matches!(
            result,
            Err(LongTextError::Source(None)),
            "{name}: {result:?}"
        );
    }
}

#[tokio::test]
async fn payload_json_follows_strict_struct_decoding() {
    let mutations: [(&str, Mutation); 5] = [
        ("null raw source", |_, _, p| {
            p["rawSourceLogId"] = Value::Null;
        }),
        ("string source id", |_, _, p| {
            p["sourceLogId"] = json!("100");
        }),
        ("fractional source id", |_, _, p| {
            p["sourceLogId"] = json!(100.0);
        }),
        ("event type", |_, s, _| s.event.event_type = "2".to_owned()),
        ("numeric text", |_, _, p| p["text"] = json!(1)),
    ];
    for (name, mutate) in mutations {
        let (mut message, mut stub, mut payload) = fixture();
        mutate(&mut message, &mut stub, &mut payload);
        let result = resolver(stub, &payload).resolve(&message).await;
        assert_matches!(
            result,
            Err(LongTextError::Source(None)),
            "{name}: {result:?}"
        );
    }
}

#[tokio::test]
async fn unsliced_messages_keep_the_preview() {
    for raw in [
        "",
        " ",
        "{}",
        "null",
        r#"{"sd":false,"path":"/test/long.txt"}"#,
        r#"{"sd":null}"#,
    ] {
        let (message, stub, mut payload) = fixture();
        payload["attachment"] = json!(raw);
        let result = resolver(stub, &payload).resolve(&message).await;
        assert_eq!(result.expect(raw), message.text, "{raw:?}");
    }
}

#[tokio::test]
async fn malformed_attachments_are_rejected() {
    for raw in [
        r#"{"sd":true,"sd":true,"s":10,"path":"/x.txt"}"#,
        r#"{"sd":"true","s":10,"path":"/x.txt"}"#,
        r#"{"sd":true,"s":1e1,"path":"/x.txt"}"#,
        r#"{"sd":true,"s":10,"path":"/x.txt","k":{"a":1,"a":2}}"#,
        r#"{"sd":true,"s":10,"path":"/x.txt"} {}"#,
        "[]",
        r#"{"sd":true,"s":10,"path":"/x.json"}"#,
    ] {
        let (message, stub, mut payload) = fixture();
        payload["attachment"] = json!(raw);
        let result = resolver(stub, &payload).resolve(&message).await;
        assert_matches!(result, Err(LongTextError::Attachment), "{raw}: {result:?}");
    }
}

#[test]
fn hung_lookups_expire_at_the_resolve_deadline() {
    let (message, mut stub, payload) = fixture();
    stub.hang = true;
    let resolver = resolver(stub, &payload);
    let started = std::time::Instant::now();
    let (error, waited) = resolve_blocking(async {
        let before = tokio::time::Instant::now();
        let result = resolver.resolve(&message).await;
        (result.expect_err("hung lookup"), before.elapsed())
    });
    assert_eq!(
        Chain(&error).to_string(),
        "long text source unavailable or mismatched: deadline has elapsed"
    );
    assert_eq!(waited, RESOLVE_TIMEOUT);
    assert!(started.elapsed() < RESOLVE_TIMEOUT);
}

#[tokio::test]
async fn failed_lookups_keep_the_reader_error() {
    let (message, mut stub, payload) = fixture();
    stub.fail = true;
    let error = resolver(stub, &payload)
        .resolve(&message)
        .await
        .expect_err("failed lookup");
    assert_eq!(
        Chain(&error).to_string(),
        "long text source unavailable or mismatched: unavailable"
    );
}

struct HungDns;

impl Resolve for HungDns {
    fn resolve(&self, _: Name) -> Resolving {
        Box::pin(std::future::pending())
    }
}

#[test]
fn hung_downloads_expire_at_the_resolve_deadline() {
    let (message, stub, payload) = fixture();
    let client = reqwest::Client::builder()
        .dns_resolver(Arc::new(HungDns))
        .build()
        .expect("client");
    let resolver = Resolver {
        client,
        ..resolver(stub, &payload)
    };
    let (error, waited) = resolve_blocking(async {
        let before = tokio::time::Instant::now();
        let result = resolver.resolve(&message).await;
        (result.expect_err("hung download"), before.elapsed())
    });
    assert_eq!(
        Chain(&error).to_string(),
        "long text download failed: deadline has elapsed"
    );
    assert_eq!(waited, RESOLVE_TIMEOUT);
}

#[test]
fn candidates_use_the_utf16_preview_boundary() {
    let message = |kind: &str, text: String| IncomingMessage {
        message_type: kind.to_owned(),
        text,
        ..IncomingMessage::default()
    };
    assert!(!is_candidate(&message("1", "가".repeat(3998))));
    assert!(is_candidate(&message("1", "가".repeat(3999))));
    assert!(is_candidate(&message(
        "1",
        format!("{}가", "😀".repeat(1999))
    )));
    assert!(!is_candidate(&message("18", "가".repeat(3999))));
}
