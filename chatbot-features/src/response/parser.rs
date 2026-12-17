use chatbot_platform::jsonstrict::{self, JsonObject};
use serde::Deserialize;

use super::text;
use super::{Artifact, AssistantResponse, Error, Invalid, Mode, Source};

#[derive(Default, Deserialize)]
struct RawResponse {
    #[serde(default)]
    response_mode: Option<String>,
    #[serde(default)]
    answer_body: Option<String>,
    #[serde(default)]
    artifact: Option<JsonObject<RawArtifact>>,
    #[serde(default)]
    sources: Option<RawSources>,
}

type RawSources = Vec<Option<JsonObject<RawSource>>>;

#[derive(Deserialize)]
struct RawArtifact {
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct RawSource {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

pub struct Inspected {
    pub answer_body: Option<String>,
    pub artifact_content: Option<String>,
    pub response: Result<AssistantResponse, Error>,
}

pub fn inspect(raw: &str) -> Inspected {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Inspected {
            answer_body: None,
            artifact_content: None,
            response: Err(Error::EmptyPayload),
        };
    }
    let decoded = match jsonstrict::from_str::<Option<JsonObject<RawResponse>>>(trimmed) {
        Ok(value) => value.map_or_default(|JsonObject(raw)| raw),
        Err(error) => {
            return Inspected {
                answer_body: None,
                artifact_content: None,
                response: Err(Error::Json(error)),
            };
        }
    };
    let answer_body = decoded.answer_body.clone();
    let artifact_content = decoded
        .artifact
        .as_ref()
        .and_then(|JsonObject(artifact)| artifact.content.clone());
    Inspected {
        answer_body,
        artifact_content,
        response: build_response(decoded),
    }
}

pub fn parse(raw: &str) -> Result<AssistantResponse, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::EmptyPayload);
    }
    let raw = jsonstrict::from_str::<Option<JsonObject<RawResponse>>>(trimmed)
        .map_err(Error::Json)?
        .map_or_default(|JsonObject(raw)| raw);
    build_response(raw)
}

fn build_response(raw: RawResponse) -> Result<AssistantResponse, Error> {
    let mode = text(raw.response_mode);
    let mode = mode.trim();
    let mut response = AssistantResponse {
        response_mode: Mode::parse(mode)
            .ok_or_else(|| Error::ParseValidation(Invalid::Mode(mode.to_owned())))?,
        answer_body: text(raw.answer_body),
        artifact: raw.artifact.map(|JsonObject(artifact)| Artifact {
            format: text(artifact.format),
            file_name: text(artifact.file_name),
            language: text(artifact.language),
            content: text(artifact.content),
        }),
        search_status: None,
        sources: raw
            .sources
            .unwrap_or_default()
            .into_iter()
            .map(|source| {
                let source = source.map_or(
                    RawSource {
                        title: None,
                        url: None,
                    },
                    |JsonObject(source)| source,
                );
                Source {
                    title: text(source.title),
                    url: text(source.url),
                }
            })
            .collect(),
        input_video_urls: Vec::new(),
    };
    response.normalize();
    response.validate().map_err(Error::ParseValidation)?;
    Ok(response)
}
