use chatbot_platform::jsonstrict::nullable;
use serde::{Deserialize, Serialize};

use super::deserialize::{nullable_elements, nullable_objects, optional_object};
use super::timestamp::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    #[serde(default, deserialize_with = "nullable")]
    pub turn_id: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub exchange_id: i64,
    pub role: Role,
    #[serde(default, deserialize_with = "nullable")]
    pub content: String,
    #[serde(default, deserialize_with = "nullable")]
    pub created_at: Timestamp,
    #[serde(default, deserialize_with = "nullable")]
    pub replay_tokens_est: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentMeta {
    #[serde(default, deserialize_with = "nullable")]
    pub turn_seq: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub exchange_seq: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub recent_turns_exact: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub recent_exchanges_exact: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub recent_replay_tokens_est: i64,
    #[serde(
        rename = "last_request_input_tokens_actual",
        default,
        deserialize_with = "nullable"
    )]
    pub last_request_input_tokens: i64,
    #[serde(
        rename = "last_request_output_tokens_actual",
        default,
        deserialize_with = "nullable"
    )]
    pub last_request_output_tokens: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub last_request_cached_input_tokens: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub last_model: String,
    #[serde(default, deserialize_with = "nullable")]
    pub overflow_flag: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalState {
    #[serde(default, deserialize_with = "nullable")]
    pub schema_version: i64,
    #[serde(
        default,
        deserialize_with = "optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_goal: Option<GoalField>,
    #[serde(default, deserialize_with = "nullable_objects")]
    pub facts: Vec<Item>,
    #[serde(default, deserialize_with = "nullable_objects")]
    pub constraints: Vec<Item>,
    #[serde(default, deserialize_with = "nullable_objects")]
    pub decisions: Vec<DecisionItem>,
    #[serde(default, deserialize_with = "nullable_objects")]
    pub open_items: Vec<OpenItem>,
    #[serde(default, deserialize_with = "nullable_objects")]
    pub artifacts: Vec<ArtifactItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalField {
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(default, deserialize_with = "nullable")]
    pub priority: String,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_turn_id: i64,
    #[serde(default, deserialize_with = "nullable_elements")]
    pub evidence_turn_ids: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub priority: String,
    #[serde(default, deserialize_with = "nullable")]
    pub last_touched_turn_id: i64,
    #[serde(default, deserialize_with = "nullable_elements")]
    pub evidence_turn_ids: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionItem {
    #[serde(flatten)]
    pub item: Item,
    #[serde(default, deserialize_with = "nullable")]
    pub topic: String,
    #[serde(default, deserialize_with = "nullable")]
    pub decision: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenItem {
    #[serde(flatten)]
    pub item: Item,
    #[serde(default, deserialize_with = "nullable")]
    pub owner: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactItem {
    #[serde(flatten)]
    pub item: Item,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(default, deserialize_with = "nullable")]
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMeta {
    #[serde(default, deserialize_with = "nullable")]
    pub summary_version: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub segment_seq: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub last_compacted_turn_id: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub last_compacted_exchange_id: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub state_hash: String,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub state: CanonicalState,
    pub state_meta: StateMeta,
    pub recent: Vec<Turn>,
    pub recent_meta: RecentMeta,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestUsage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cached_input: i64,
    pub reasoning_output: i64,
}
