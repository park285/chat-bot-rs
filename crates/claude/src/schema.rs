mod decode;
mod field;
mod render;
mod transform;

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use thiserror::Error;

use field::Field;

const ANNOTATIONS: [&str; 2] = ["description", "title"];

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Bool(bool),
    Object(Fields),
}

impl Node {
    const fn is_zero(&self) -> bool {
        match self {
            Self::Bool(_) => false,
            Self::Object(fields) => fields.is_empty(),
        }
    }
}

pub type Fields = BTreeMap<Field, Slot>;
pub type Entry = (String, Option<Node>);
pub type SubMap = BTreeMap<String, Option<Node>>;
pub type StringLists = BTreeMap<String, Option<Vec<String>>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    Str(String),
    True,
    Uint(u64),
    Number(String),
    Any(Value),
    AnyList(Vec<Value>),
    StrList(Vec<String>),
    Sub(Node),
    SubList(Vec<Option<Node>>),
    SubMap(SubMap),
    Ordered(Vec<Entry>),
    StrListMap(StringLists),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SchemaError {
    #[error("claude response JSON schema is empty")]
    Empty,
    #[error("claude response JSON schema transform failed")]
    TransformFailed,
}

pub fn output_schema(schema: &Map<String, Value>) -> Result<Map<String, Value>, SchemaError> {
    if schema.is_empty() {
        return Err(SchemaError::Empty);
    }
    let normalized = split_type_union(schema);
    let Ok(Some(mut root)) = decode::node(&normalized) else {
        return Err(SchemaError::TransformFailed);
    };
    transform::apply(&mut root);
    match serde_json::from_str(&render::encode(&root)) {
        Ok(Value::Object(transformed)) if !transformed.is_empty() => Ok(transformed),
        _ => Err(SchemaError::TransformFailed),
    }
}

pub fn type_unions_to_any_of(value: &Value) -> Value {
    match value {
        Value::Object(members) => split_type_union(members),
        Value::Array(items) => Value::Array(items.iter().map(type_unions_to_any_of).collect()),
        other => other.clone(),
    }
}

fn split_type_union(members: &Map<String, Value>) -> Value {
    let converted: Map<String, Value> = members
        .iter()
        .map(|(key, child)| (key.clone(), type_unions_to_any_of(child)))
        .collect();
    let Some(Value::Array(types)) = converted.get("type") else {
        return Value::Object(converted);
    };
    let mut outer: Map<String, Value> = converted
        .iter()
        .filter(|(key, _)| ANNOTATIONS.contains(&key.as_str()))
        .map(|(key, child)| (key.clone(), child.clone()))
        .collect();
    let branches = types
        .iter()
        .map(|schema_type| branch(&converted, schema_type))
        .collect();
    outer.insert("anyOf".to_owned(), Value::Array(branches));
    Value::Object(outer)
}

fn branch(converted: &Map<String, Value>, schema_type: &Value) -> Value {
    if schema_type == "null" {
        return json!({"type": "null"});
    }
    let mut branch: Map<String, Value> = converted
        .iter()
        .filter(|(key, _)| *key != "type" && !ANNOTATIONS.contains(&key.as_str()))
        .map(|(key, child)| (key.clone(), child.clone()))
        .collect();
    branch.insert("type".to_owned(), schema_type.clone());
    Value::Object(branch)
}
