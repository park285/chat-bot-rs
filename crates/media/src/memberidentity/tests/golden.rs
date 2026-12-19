use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chatbot_session::messages::Catalog;
use serde_json::Value;

use super::super::{Controller, Deps};
use super::{DEFAULT_TEMPLATES, Recorder};
use crate::profile::Roster;
use chatbot_features::types::MessageContext;

#[tokio::test]
async fn member_identity_substitutes_placeholders_in_one_pass() {
    let recorder = Recorder::default();
    let controller = Controller::<Recorder, Recorder>::new(Deps {
        replier: recorder.clone(),
        catalog: Arc::new(Catalog::from_yaml(DEFAULT_TEMPLATES).expect("templates")),
        roster: Arc::new(Roster::new(HashMap::new(), HashMap::new())),
        projection: None,
        banned_user_ids: HashSet::new(),
    });
    let ctx = MessageContext {
        room_id: "room-1".to_owned(),
        user_id: "u1".to_owned(),
        ..MessageContext::default()
    };
    let payload = r#"{"type":"member_nickname_updated","chatId":100,"sourceLogId":1,"userId":1,"previousDisplayName":"{NewNickname}","currentDisplayName":"새닉네임","createdAtMs":1778226335000}"#;
    let handled = controller
        .handle_event("member_nickname_updated", payload, &ctx)
        .await;
    assert!(handled);
    let messages: Vec<String> = recorder.with(|recorded| {
        recorded
            .sends
            .iter()
            .filter_map(|send| send["message"].as_str().map(str::to_owned))
            .collect()
    });
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("{NewNickname}"), "{}", messages[0]);
    assert!(messages[0].contains("새닉네임"), "{}", messages[0]);
    let _: Value = serde_json::from_str(payload).expect("valid json");
}
