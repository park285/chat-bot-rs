use chatbot_platform::jsonstrict::JsonObject;
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use super::stream::{Decoded, provider_token};
use crate::ai::Citation;
use crate::ai::exchange::nullable;
use crate::websearch::Grounding;

const TEXT: &str = "text";
const SERVER_TOOL_USE: &str = "server_tool_use";
const WEB_SEARCH_TOOL_RESULT: &str = "web_search_tool_result";
const WEB_SEARCH_RESULT: &str = "web_search_result";
const WEB_SEARCH_ERROR: &str = "web_search_tool_result_error";
const UNKNOWN_ERROR_CODE: &str = "unknown";

#[derive(Debug, Error)]
pub enum ResponseError {
    #[error("parse web_search_tool_result: decode web_search_tool_result error")]
    ToolError(#[source] serde_json::Error),
    #[error("parse web_search_tool_result: decode web_search_tool_result content")]
    ToolContent(#[source] serde_json::Error),
    #[error(
        "anthropic messages web_search tool failed: error_code {}",
        .0.join(",")
    )]
    SearchToolFailed(Vec<String>),
}

#[derive(Deserialize)]
struct ToolError {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    error_code: String,
}

#[derive(Deserialize)]
struct SearchResult {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    title: String,
    #[serde(default, deserialize_with = "nullable")]
    url: String,
}

enum ToolResult {
    Empty,
    Sources(Vec<Citation>),
    Failed(String),
}

pub fn parse(decoded: &Decoded) -> Result<Grounding, ResponseError> {
    let mut texts = Vec::new();
    let mut sources = Vec::new();
    let mut codes = Vec::new();
    let mut tool_uses = 0_i64;
    for block in &decoded.blocks {
        match block.kind.as_str() {
            TEXT => texts.extend(Some(block.text.trim()).filter(|text| !text.is_empty())),
            SERVER_TOOL_USE => tool_uses += 1,
            WEB_SEARCH_TOOL_RESULT => match tool_result(&block.content)? {
                ToolResult::Empty => {}
                ToolResult::Sources(found) => sources.extend(found),
                ToolResult::Failed(code) => codes.push(code),
            },
            _ => {}
        }
    }
    if texts.is_empty() && !codes.is_empty() {
        return Err(ResponseError::SearchToolFailed(codes));
    }
    Ok(Grounding {
        brief: texts.join("\n"),
        sources,
        search_requests: decoded.usage.web_search_requests().unwrap_or(tool_uses),
    })
}

fn tool_result(content: &Value) -> Result<ToolResult, ResponseError> {
    match content {
        Value::Object(_) => {
            let JsonObject(error) =
                JsonObject::<ToolError>::deserialize(content).map_err(ResponseError::ToolError)?;
            if error.kind != WEB_SEARCH_ERROR {
                return Ok(ToolResult::Empty);
            }
            let code = provider_token(&error.error_code);
            Ok(ToolResult::Failed(if code.is_empty() {
                UNKNOWN_ERROR_CODE.to_owned()
            } else {
                code
            }))
        }
        Value::Array(_) => {
            let results = Vec::<Option<JsonObject<SearchResult>>>::deserialize(content)
                .map_err(ResponseError::ToolContent)?;
            Ok(ToolResult::Sources(
                results
                    .into_iter()
                    .flatten()
                    .filter(|JsonObject(result)| result.kind == WEB_SEARCH_RESULT)
                    .map(|JsonObject(result)| Citation {
                        title: result.title,
                        url: result.url,
                    })
                    .collect(),
            ))
        }
        _ => Ok(ToolResult::Empty),
    }
}
