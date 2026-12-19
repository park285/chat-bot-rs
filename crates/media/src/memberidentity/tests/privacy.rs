use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chatbot_session::messages::Catalog;

use super::super::{Controller, Deps};
use super::{DEFAULT_TEMPLATES, Logs, Recorder};
use crate::profile::{Roster, log_ref};
use chatbot_features::types::MessageContext;

const PREVIOUS_NICKNAME: &str = "카푸치노";
const CURRENT_NICKNAME: &str = "카푸카푸";
const CANARY_USER_ID: &str = "8691114094424718810";
const EVENT_TYPE: &str = "member_nickname_updated";
const NICKNAME_EVENT: &str = r#"{"type":"member_nickname_updated","sourceLogId":165595,"chatId":18479861808840308,"userId":8691114094424718810,"previousDisplayName":"카푸치노","currentDisplayName":"카푸카푸","createdAtMs":1778226335000}"#;
const TRUNCATED_EVENT: &str = r#"{"type":"member_nickname_updated","userId":8691114094424718810,"previousDisplayName":"카푸치노","currentDisplayName":"카푸카푸""#;

fn controller(recorder: &Recorder) -> Controller<Recorder, Recorder> {
    let catalog = Catalog::from_yaml(DEFAULT_TEMPLATES).expect("templates");
    Controller::new(Deps {
        replier: recorder.clone(),
        catalog: Arc::new(catalog),
        roster: Arc::new(Roster::new(HashMap::new(), HashMap::new())),
        projection: Some(recorder.clone()),
        banned_user_ids: HashSet::new(),
    })
}

fn sent_messages(recorder: &Recorder) -> Vec<String> {
    recorder.with(|recorded| {
        recorded
            .sends
            .iter()
            .map(|send| send["message"].as_str().unwrap_or_default().to_owned())
            .collect()
    })
}

#[tokio::test]
async fn nickname_update_logs_no_display_names_or_raw_user_id() {
    let (logs, _capture) = Logs::capture();
    let recorder = Recorder::default();
    let handled = controller(&recorder)
        .handle_event(EVENT_TYPE, NICKNAME_EVENT, &MessageContext::default())
        .await;
    assert!(handled);
    assert_eq!(logs.messages(), ["member_nickname_updated_received"]);
    assert_eq!(
        logs.field("member_nickname_updated_received", "user_id"),
        log_ref(CANARY_USER_ID)
    );
    logs.assert_absent(&[PREVIOUS_NICKNAME, CURRENT_NICKNAME, CANARY_USER_ID]);
    let sent = sent_messages(&recorder);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains(CURRENT_NICKNAME), "{sent:?}");
}

#[tokio::test]
async fn undecodable_event_logs_only_its_size() {
    let (logs, _capture) = Logs::capture();
    let recorder = Recorder::default();
    let meta = MessageContext {
        user_id: CANARY_USER_ID.to_owned(),
        ..MessageContext::default()
    };
    controller(&recorder)
        .handle_event(EVENT_TYPE, TRUNCATED_EVENT, &meta)
        .await;
    let event = "member_identity_event_decode_failed";
    assert_eq!(logs.messages(), [event]);
    assert_eq!(
        logs.field(event, "payload_bytes"),
        TRUNCATED_EVENT.len().to_string()
    );
    logs.assert_absent(&[PREVIOUS_NICKNAME, CURRENT_NICKNAME, CANARY_USER_ID]);
    assert_eq!(sent_messages(&recorder), Vec::<String>::new());
}

#[tokio::test]
async fn projection_invalidation_failure_logs_no_display_names() {
    let (logs, _capture) = Logs::capture();
    let recorder = Recorder::default();
    recorder.with(|recorded| recorded.refuse_heads = true);
    controller(&recorder)
        .handle_event(EVENT_TYPE, NICKNAME_EVENT, &MessageContext::default())
        .await;
    assert_eq!(
        logs.messages(),
        [
            "nickname_projection_advance_head_failed",
            "member_nickname_updated_received",
        ]
    );
    logs.assert_absent(&[PREVIOUS_NICKNAME, CURRENT_NICKNAME, CANARY_USER_ID]);
    assert_eq!(sent_messages(&recorder).len(), 1);
}
