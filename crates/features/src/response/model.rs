use chatbot_platform::plaintext;

use super::error::Invalid;
use super::normalize::trim_in_place;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::EnumString)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum Mode {
    Answer,
    Clarification,
    Refusal,
    Artifact,
}

impl Mode {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum SearchStatus {
    NotApplicable,
    WebSearchUsed,
    WebSearchNoResults,
}

impl SearchStatus {
    pub(super) const ALL: [Self; 3] = [
        Self::NotApplicable,
        Self::WebSearchUsed,
        Self::WebSearchNoResults,
    ];
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artifact {
    pub format: String,
    pub file_name: String,
    pub language: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantResponse {
    pub response_mode: Mode,
    pub answer_body: String,
    pub artifact: Option<Artifact>,
    pub search_status: Option<SearchStatus>,
    pub sources: Vec<Source>,
    pub input_video_urls: Vec<String>,
}

impl AssistantResponse {
    pub fn normalize(&mut self) {
        trim_in_place(&mut self.answer_body);
        if let Some(artifact) = &mut self.artifact {
            artifact.format = plaintext::lower(artifact.format.trim());
            trim_in_place(&mut artifact.file_name);
            artifact.language = plaintext::lower(artifact.language.trim());
        }
        for source in &mut self.sources {
            trim_in_place(&mut source.title);
            trim_in_place(&mut source.url);
        }
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        self.validate_fields(|value| value).map(|_| ())
    }

    pub(super) fn validate_fields(&self, field: fn(&str) -> &str) -> Result<&str, Invalid> {
        let body = self.answer_body.trim();
        if body.is_empty() {
            return Err(Invalid::EmptyAnswerBody);
        }
        self.validate_artifact(field)?;
        for (index, source) in self.sources.iter().enumerate() {
            if field(&source.title).is_empty() {
                return Err(Invalid::EmptySourceTitle(index));
            }
            if field(&source.url).is_empty() {
                return Err(Invalid::EmptySourceUrl(index));
            }
        }
        Ok(body)
    }

    fn validate_artifact(&self, field: fn(&str) -> &str) -> Result<(), Invalid> {
        let artifact = match (self.response_mode, &self.artifact) {
            (Mode::Artifact, Some(artifact)) => artifact,
            (Mode::Artifact, None) => return Err(Invalid::MissingArtifact),
            (_, Some(_)) => return Err(Invalid::UnexpectedArtifact),
            (_, None) => return Ok(()),
        };
        if field(&artifact.format).is_empty() {
            return Err(Invalid::EmptyArtifactField("format"));
        }
        if field(&artifact.file_name).is_empty() {
            return Err(Invalid::EmptyArtifactField("file_name"));
        }
        if artifact.content.is_empty() {
            return Err(Invalid::EmptyArtifactField("content"));
        }
        Ok(())
    }
}
