use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chatbot_session::messages::Catalog;
use serde_json::Value;

use super::super::{Controller, Deps};
use super::{DEFAULT_TEMPLATES, Recorder};
use crate::profile::Roster;
use chatbot_features::types::MessageContext;

const EVENT: &str = r#"{"type":"member_nickname_updated","sourceLogId":10,"chatId":100,"userId":5,"previousDisplayName":"이전닉","currentDisplayName":"현재닉","createdAtMs":1778226335000}"#;

#[tokio::test]
async fn nickname_change_is_announced_without_a_projection_store() {
    let recorder = Recorder::default();
    let controller: Controller<Recorder, Recorder> = Controller::new(Deps {
        replier: recorder.clone(),
        catalog: Arc::new(Catalog::from_yaml(DEFAULT_TEMPLATES).expect("templates")),
        roster: Arc::new(Roster::new(HashMap::new(), HashMap::new())),
        projection: None,
        banned_user_ids: HashSet::new(),
    });
    controller
        .handle_nickname_updated(EVENT, &MessageContext::default())
        .await;
    let (messages, heads) = recorder.with(|recorded| {
        let messages: Vec<Value> = recorded
            .sends
            .iter()
            .map(|send| send["message"].clone())
            .collect();
        (messages, recorded.heads.len())
    });
    assert_eq!(
        messages,
        ["닉네임이 변경되었어요!\n이전 닉네임: 이전닉\n현재 닉네임: 현재닉"]
    );
    assert_eq!(heads, 0);
}

#[tokio::test]
async fn a_banned_users_change_raises_the_head_without_an_announcement() {
    let recorder = Recorder::default();
    let controller: Controller<Recorder, Recorder> = Controller::new(Deps {
        replier: recorder.clone(),
        catalog: Arc::new(Catalog::from_yaml(DEFAULT_TEMPLATES).expect("templates")),
        roster: Arc::new(Roster::new(HashMap::new(), HashMap::new())),
        projection: Some(recorder.clone()),
        banned_user_ids: HashSet::from(["5".to_owned()]),
    });
    controller
        .handle_nickname_updated(EVENT, &MessageContext::default())
        .await;
    let (sends, heads) = recorder.with(|recorded| (recorded.sends.len(), recorded.heads.len()));
    assert_eq!((sends, heads), (0, 1));
}
