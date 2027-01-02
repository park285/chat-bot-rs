use chatbot_platform::jsonstrict::nullable;
use serde::{Deserialize, Serialize};

use super::deserialize::{nullable_elements, nullable_objects, optional_object};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    #[serde(default, deserialize_with = "nullable")]
    pub patch_schema_version: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub merge_version: i64,
    #[serde(
        default,
        deserialize_with = "optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub set_session_goal: Option<GoalPatch>,
    #[serde(
        default,
        deserialize_with = "nullable_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub upsert_facts: Vec<PatchItem>,
    #[serde(
        default,
        deserialize_with = "nullable_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub upsert_constraints: Vec<PatchItem>,
    #[serde(
        default,
        deserialize_with = "nullable_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub upsert_decisions: Vec<PatchDecision>,
    #[serde(
        default,
        deserialize_with = "nullable_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub upsert_open_items: Vec<PatchOpenItem>,
    #[serde(
        default,
        deserialize_with = "nullable_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub upsert_artifacts: Vec<PatchArtifact>,
    #[serde(default, deserialize_with = "nullable")]
    pub segment_summary: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalPatch {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub priority: String,
    #[serde(default, deserialize_with = "nullable_elements")]
    pub evidence_turn_ids: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchItem {
    #[serde(default)]
    pub target_id: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub priority: String,
    #[serde(default, deserialize_with = "nullable_elements")]
    pub evidence_turn_ids: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchDecision {
    #[serde(flatten)]
    pub item: PatchItem,
    #[serde(default, deserialize_with = "nullable")]
    pub topic: String,
    #[serde(default, deserialize_with = "nullable")]
    pub decision: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchOpenItem {
    #[serde(flatten)]
    pub item: PatchItem,
    #[serde(default, deserialize_with = "nullable")]
    pub owner: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchArtifact {
    #[serde(flatten)]
    pub item: PatchItem,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(default, deserialize_with = "nullable")]
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExistingIndex {
    pub facts: Vec<IndexEntry>,
    pub constraints: Vec<IndexEntry>,
    pub decisions: Vec<IndexEntry>,
    pub artifacts: Vec<IndexEntry>,
    pub open_items: Vec<IndexEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct IndexEntry {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub topic: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
}
