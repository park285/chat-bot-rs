mod casual;
mod search;

use chatbot_guard::outputguard::Restricted;
use chatbot_platform::digest::log_ref;
use chatbot_platform::plaintext::{lossy_string, render_math_markdown};

pub use casual::{compact_casual_text, is_casual_prompt};
pub use search::apply_search_metadata;
use thiserror::Error;

use chatbot_emoticon::parse::CommandKind;
use chatbot_features::artifact::{self, Format, Prepared};
use chatbot_features::response::{
    self, AssistantResponse, Mode, RenderContext, Renderer, SearchStatus, resolve_locale,
};
use chatbot_features::types::MessageContext;
use chatbot_provider::ai::CompletionResult;
use chatbot_session::prompt::GenerationProtection;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub reply_text: String,
    pub storage_text: String,
    pub artifact: Option<Prepared>,
}

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("parse strict question response")]
    Parse(#[source] response::Error),
    #[error("prepare generated artifact")]
    Artifact(#[source] artifact::Error),
    #[error("render unavailable search status")]
    UnavailableSearch(#[source] response::Error),
    #[error("render input video evidence")]
    InputVideos(#[source] response::Error),
    #[error("reply or storage text contains NUL")]
    Nul,
    #[error("validate reply text")]
    Reply(#[source] Restricted),
    #[error("validate storage text")]
    Storage(#[source] Restricted),
    #[error("validate artifact content")]
    ArtifactContent(#[source] Restricted),
    #[error("output processing canceled")]
    Canceled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    ParseFailed,
    RenderFailed,
}

impl Fallback {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ParseFailed => "parse_failed",
            Self::RenderFailed => "render_failed",
        }
    }
}

pub struct Presenter<'a> {
    pub renderer: &'a Renderer,
    pub context: &'a MessageContext,
    pub prompt: &'a str,
    pub kind: CommandKind,
}

impl Presenter<'_> {
    pub fn prepare(&self, completion: &CompletionResult) -> Result<Output, OutputError> {
        self.prepare_with(completion, None)
    }

    pub fn prepare_with(
        &self,
        completion: &CompletionResult,
        parsed: Option<Result<AssistantResponse, response::Error>>,
    ) -> Result<Output, OutputError> {
        let mut parsed = parsed
            .unwrap_or_else(|| response::parse(&completion.text))
            .map_err(|error| {
                self.fallback(Fallback::ParseFailed, &error);
                OutputError::Parse(error)
            })?;
        apply_search_metadata(&mut parsed, completion);
        let Some(requested) = parsed
            .artifact
            .as_ref()
            .filter(|_| parsed.response_mode == Mode::Artifact)
        else {
            return self.parsed(parsed);
        };
        let format = requested
            .format
            .parse::<Format>()
            .map_err(OutputError::Artifact)?;
        let prepared = artifact::prepare(&artifact::Request {
            format,
            file_name: &requested.file_name,
            language: &requested.language,
            content: &requested.content,
        })
        .map_err(OutputError::Artifact)?;
        if parsed.search_status == Some(SearchStatus::Unavailable)
            || !parsed.input_video_urls.is_empty()
        {
            let mut output = self.parsed(parsed)?;
            output.artifact = Some(prepared);
            return Ok(output);
        }
        let storage_text = storage_text(parsed.answer_body);
        Ok(Output {
            reply_text: render_math_markdown(&storage_text),
            storage_text,
            artifact: Some(prepared),
        })
    }

    fn parsed(&self, mut parsed: AssistantResponse) -> Result<Output, OutputError> {
        if parsed.response_mode != Mode::Artifact
            && self.kind == CommandKind::Ask
            && is_casual_prompt(self.prompt)
        {
            parsed.answer_body = compact_casual_text(&parsed.answer_body);
            if parsed.search_status != Some(SearchStatus::Unavailable)
                && parsed.input_video_urls.is_empty()
            {
                return Ok(Output {
                    reply_text: render_math_markdown(&parsed.answer_body),
                    storage_text: parsed.answer_body,
                    artifact: None,
                });
            }
        }
        let context = RenderContext {
            locale: resolve_locale(self.prompt).to_owned(),
        };
        let reply_text = match self.renderer.render(&parsed, &context) {
            Ok(rendered) => render_math_markdown(&rendered),
            Err(error) => {
                self.fallback(Fallback::RenderFailed, &error);
                if parsed.search_status == Some(SearchStatus::Unavailable) {
                    return Err(OutputError::UnavailableSearch(error));
                }
                if !parsed.input_video_urls.is_empty() {
                    return Err(OutputError::InputVideos(error));
                }
                render_math_markdown(parsed.answer_body.trim())
            }
        };
        Ok(Output {
            reply_text,
            storage_text: storage_text(parsed.answer_body),
            artifact: None,
        })
    }

    fn fallback(&self, reason: Fallback, error: &response::Error) {
        stage!(
            info,
            self.context,
            self.kind,
            "structured_output_fallback",
            reason = reason.as_str(),
            error = error as &(dyn std::error::Error + 'static)
        );
        tracing::warn!(
            room = %self.context.room_id,
            user_id = %log_ref(&self.context.user_id),
            reason = reason.as_str(),
            error = error as &(dyn std::error::Error + 'static),
            "structured_output_fallback"
        );
    }
}

fn storage_text(mut body: String) -> String {
    body.truncate(body.trim_end().len());
    let leading = body.len() - body.trim_start().len();
    if leading > 0 {
        body.drain(..leading);
    }
    body
}

pub fn validate(protection: &GenerationProtection, output: &Output) -> Result<(), OutputError> {
    if output.reply_text.contains('\0') || output.storage_text.contains('\0') {
        return Err(OutputError::Nul);
    }
    protection
        .validate(&output.reply_text)
        .map_err(OutputError::Reply)?;
    let storage = output.storage_text.trim();
    if !storage.is_empty() && storage != output.reply_text {
        protection.validate(storage).map_err(OutputError::Storage)?;
    }
    if let Some(prepared) = &output.artifact {
        protection
            .validate(&lossy_string(prepared.content()))
            .map_err(OutputError::ArtifactContent)?;
    }
    Ok(())
}
