use chatbot_platform::jsonstrict::{self, JsonObject};
use serde::Deserialize;

use super::{
    error::{Error, Invalid},
    model::{Artifact, AssistantResponse, Mode, Source},
};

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
    match decode(raw) {
        Ok(decoded) => Inspected {
            answer_body: decoded.answer_body.clone(),
            artifact_content: decoded
                .artifact
                .as_ref()
                .and_then(|JsonObject(artifact)| artifact.content.clone()),
            response: build_response(decoded),
        },
        Err(error) => Inspected {
            answer_body: None,
            artifact_content: None,
            response: Err(error),
        },
    }
}

pub fn parse(raw: &str) -> Result<AssistantResponse, Error> {
    decode(raw).and_then(build_response)
}

fn decode(raw: &str) -> Result<RawResponse, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::EmptyPayload);
    }
    jsonstrict::from_str::<Option<JsonObject<RawResponse>>>(trimmed)
        .map(|value| value.map_or_default(|JsonObject(raw)| raw))
        .map_err(Error::Json)
}

fn build_response(raw: RawResponse) -> Result<AssistantResponse, Error> {
    let mode = raw.response_mode.unwrap_or_default();
    let mode = mode.trim();
    let mut response = AssistantResponse {
        response_mode: Mode::parse(mode)
            .ok_or_else(|| Error::ParseValidation(Invalid::Mode(mode.to_owned())))?,
        answer_body: raw.answer_body.unwrap_or_default(),
        artifact: raw.artifact.map(|JsonObject(artifact)| Artifact {
            format: artifact.format.unwrap_or_default(),
            file_name: artifact.file_name.unwrap_or_default(),
            language: artifact.language.unwrap_or_default(),
            content: artifact.content.unwrap_or_default(),
        }),
        search_status: None,
        sources: raw
            .sources
            .unwrap_or_default()
            .into_iter()
            .map(|source| {
                source.map_or_default(|JsonObject(source)| Source {
                    title: source.title.unwrap_or_default(),
                    url: source.url.unwrap_or_default(),
                })
            })
            .collect(),
        input_video_urls: Vec::new(),
    };
    response.normalize();
    response.validate().map_err(Error::ParseValidation)?;
    Ok(response)
}
