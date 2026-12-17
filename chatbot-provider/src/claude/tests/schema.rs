use serde_json::{Value, json};

use super::object;
use crate::claude::SchemaError;
use crate::claude::schema::{output_schema, type_unions_to_any_of};

const BOT_SCHEMA: &str = include_str!("../../../../configs/schemas/bot.json");

#[test]
fn production_schema_loses_unsupported_constraints() {
    let schema = object(serde_json::from_str(BOT_SCHEMA).expect("bot schema"));
    let transformed = output_schema(&schema).expect("transform");
    let encoded = Value::Object(transformed).to_string();
    for rejected in [
        r#""maxItems":"#,
        r#""maxLength":"#,
        r#""minLength":"#,
        r#""minimum":"#,
        r#""type":["#,
    ] {
        assert!(!encoded.contains(rejected), "{rejected} in {encoded}");
    }
}

#[test]
fn type_unions_split_into_any_of_branches() {
    let original = json!({
        "description": "goal",
        "type": ["object", "null"],
        "required": ["text"],
        "properties": {"text": {"type": ["string", "null"]}}
    });
    let converted = type_unions_to_any_of(&original);
    assert_eq!(
        converted,
        json!({
            "anyOf": [
                {"properties": {"text": {"anyOf": [{"type": "string"}, {"type": "null"}]}}, "required": ["text"], "type": "object"},
                {"type": "null"}
            ],
            "description": "goal"
        })
    );
    assert!(original["type"].is_array());
}

#[test]
fn unsupported_keywords_move_into_the_description() {
    let schema = object(json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "format": "regex", "maxLength": 5, "default": 1e6, "description": "<name>"},
            "tags": {"type": "array", "items": {"type": "string"}, "minItems": 2, "uniqueItems": true}
        }
    }));
    let transformed = Value::Object(output_schema(&schema).expect("transform"));
    assert_eq!(
        transformed["properties"]["name"],
        json!({"description": "<name>\n\n{default: 1e+06, format: regex, maxLength: 5}", "type": "string"})
    );
    assert_eq!(
        transformed["properties"]["tags"]["description"],
        "{minItems: 2, uniqueItems: true}"
    );
    assert_eq!(transformed["additionalProperties"], false);
}

#[test]
fn degenerate_schemas_fail_like_the_sdk() {
    assert_eq!(output_schema(&object(json!({}))), Err(SchemaError::Empty));
    for schema in [
        json!({"description": "only"}),
        json!({"type": 5}),
        json!({"type": "array", "items": [{"type": "string"}]}),
        json!({"type": "string", "maxLength": -1}),
    ] {
        assert_eq!(
            output_schema(&object(schema)),
            Err(SchemaError::TransformFailed)
        );
    }
}

#[test]
fn references_and_unions_follow_the_sdk_rules() {
    let schema = object(json!({
        "$defs": {"item": {"type": "object"}},
        "oneOf": [{"$ref": "#/$defs/item", "description": "dropped"}, {"description": "zeroed"}]
    }));
    let transformed = Value::Object(output_schema(&schema).expect("transform"));
    assert_eq!(
        transformed,
        json!({
            "$defs": {"item": {"additionalProperties": false, "properties": {}, "type": "object"}},
            "anyOf": [{"$ref": "#/$defs/item"}]
        })
    );
}
