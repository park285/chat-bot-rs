use chatbot_media::ImageSource;
use chatbot_provider::ai::Message;

use crate::state::truncate_prompt;
use chatbot_features::types::ImageDownloadResult;

pub(super) const REFRESH_AFTER_EDITS: u32 = 4;
const CONTEXT_MESSAGES: usize = 8;
const CONTEXT_LINE_CHARS: usize = 500;
const CONTEXT_CHARS: usize = 2000;
const ANSWER_CHARS: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Previous,
    Upload(ImageSource),
    Reference(ImageSource),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub prompt: String,
    pub base: Base,
}

impl Base {
    pub(super) const fn reuses_state(&self) -> bool {
        matches!(self, Self::Previous | Self::Reference(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Lineage {
    Fresh,
    Continued { prompt: String, edit_count: u32 },
    Refreshed { prompt: String },
}

#[derive(Debug)]
pub(super) enum Request {
    Generate {
        prompt: String,
    },
    Edit {
        prompt: String,
        base: ImageDownloadResult,
        lineage: Lineage,
    },
}

impl Request {
    pub(super) const fn kind(&self) -> &'static str {
        match self {
            Self::Generate { .. } => "draw.generate",
            Self::Edit { .. } => "draw.edit",
        }
    }

    pub(super) const fn accepted_key(&self) -> &'static str {
        match self {
            Self::Generate { .. } => "bot.draw.accepted",
            Self::Edit { .. } => "bot.draw.edit_accepted",
        }
    }
}

pub(super) fn next_state(prompt: &str, lineage: Option<&Lineage>) -> (String, u32) {
    match lineage {
        None | Some(Lineage::Fresh) => (truncate_prompt(prompt), 0),
        Some(Lineage::Continued {
            prompt: previous,
            edit_count,
        }) => (extend(previous, prompt), edit_count.saturating_add(1)),
        Some(Lineage::Refreshed { prompt: previous }) => (extend(previous, prompt), 0),
    }
}

fn extend(previous: &str, prompt: &str) -> String {
    let previous = previous.trim();
    if previous.is_empty() {
        return truncate_prompt(prompt);
    }
    truncate_prompt(&format!("{previous}\nEdit request: {}", prompt.trim()))
}

pub(super) fn answer_text(text: &str, lineage: Option<&Lineage>) -> String {
    let mode = match lineage {
        None => "이미지 생성 완료",
        Some(Lineage::Refreshed { .. }) => "이미지 재생성 완료",
        Some(_) => "이미지 수정 완료",
    };
    let text = cut(text, ANSWER_CHARS);
    if text.is_empty() {
        mode.to_owned()
    } else {
        format!("{mode}\n{text}")
    }
}

pub(super) fn recent_context(messages: &[Message]) -> &[Message] {
    &messages[messages.len().saturating_sub(CONTEXT_MESSAGES)..]
}

pub(super) fn context_line(message: &Message) -> String {
    format!(
        "- {}: {}",
        message.role.as_str(),
        cut(&message.content, CONTEXT_LINE_CHARS)
    )
}

pub(super) fn with_context(lines: &[String], prompt: &str) -> String {
    let context = cut(&lines.join("\n"), CONTEXT_CHARS);
    if context.is_empty() {
        return prompt.to_owned();
    }
    format!(
        "Conversation context for resolving references in the latest image request:\n{context}\n\nLatest image request:\n{prompt}"
    )
}

pub(super) fn cut(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => text[..end].trim_end().to_owned(),
        None => text.to_owned(),
    }
}
