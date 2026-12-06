use chatbot::platform::jsonstrict::{self, JsonObject};
use iris_client::ReplyAcceptedResponse;
use serde::{Deserialize, Deserializer, Serialize};

pub const RECEIPT: &str = "c1-receipt";
pub const HANDOFF_COMPLETED: &str = "handoff_completed";

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct ReplyWire {
    #[serde(
        rename = "clientRequestId",
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    client_request_id: Option<String>,
    #[serde(rename = "type", deserialize_with = "nullable")]
    kind: String,
    #[serde(deserialize_with = "nullable")]
    room: String,
    #[serde(deserialize_with = "nullable")]
    data: String,
    #[serde(
        rename = "threadId",
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    thread_id: Option<String>,
    #[serde(deserialize_with = "objects", skip_serializing_if = "Vec::is_empty")]
    mentions: Vec<MentionWire>,
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct MentionWire {
    #[serde(rename = "userId", deserialize_with = "nullable")]
    user_id: i64,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    nickname: String,
    #[serde(deserialize_with = "numbers", skip_serializing_if = "Vec::is_empty")]
    at: Vec<i64>,
    #[serde(deserialize_with = "nullable", skip_serializing_if = "is_zero")]
    len: i64,
}

#[derive(Serialize)]
struct Record<'a> {
    request: &'a ReplyWire,
    response: &'a ReplyAcceptedResponse,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.filter(|value| !value.is_empty()))
}

fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

fn objects<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    let elements = Option::<Vec<Option<JsonObject<T>>>>::deserialize(deserializer)?;
    Ok(elements
        .unwrap_or_default()
        .into_iter()
        .map(|element| element.map_or_else(T::default, |JsonObject(value)| value))
        .collect())
}

fn numbers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<i64>, D::Error> {
    let elements = Option::<Vec<Option<i64>>>::deserialize(deserializer)?;
    Ok(elements
        .unwrap_or_default()
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect())
}

pub fn decode(body: &[u8]) -> Option<ReplyWire> {
    let reply: Option<JsonObject<ReplyWire>> = jsonstrict::from_slice(body).ok()?;
    Some(reply.map_or_else(ReplyWire::default, |JsonObject(reply)| reply))
}

pub fn accepted(reply: &ReplyWire) -> ReplyAcceptedResponse {
    let mut response = ReplyAcceptedResponse::default();
    response.success = true;
    response.delivery = String::from(HANDOFF_COMPLETED);
    response.request_id = String::from(RECEIPT);
    response.room.clone_from(&reply.room);
    response.kind.clone_from(&reply.kind);
    response
}

pub fn line(reply: &ReplyWire, response: &ReplyAcceptedResponse) -> serde_json::Result<String> {
    serde_json::to_string(&Record {
        request: reply,
        response,
    })
}
