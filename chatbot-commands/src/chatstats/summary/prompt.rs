use std::collections::{HashMap, HashSet};

use chatbot_features::profile::display_nickname;
use chatbot_state::prompt::sanitize_context;
use iris_client::{MemberInfo, RecentMessage};
use serde::Serialize;

pub const MESSAGE_CHARS: usize = 1024;
pub const SPEAKER_CHARS: usize = 80;
pub const MAX_MESSAGE_INPUT_BYTES: usize = 4096;
pub const MAX_SPEAKER_INPUT_BYTES: usize = 320;
pub const MAX_PROMPT_MESSAGES_BYTES: usize = 512 * 1024;
pub const OMITTED_CONTENT: &str = "Instruction-like chat content omitted.";

const TRUNCATION_MARK: &str = " \u{2026}[truncated]";
const ARRAY_OVERHEAD: usize = 4;
const ENTRY_OVERHEAD: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceMessage {
    id: i64,
    user_id: i64,
    speaker: String,
    message: String,
    created_at: i64,
}

impl SourceMessage {
    pub fn from_recent(message: &RecentMessage, speaker: &str) -> Self {
        Self {
            id: message.sequence_id,
            user_id: message.user_id,
            speaker: bounded(speaker, MAX_SPEAKER_INPUT_BYTES),
            message: bounded(&message.message, MAX_MESSAGE_INPUT_BYTES),
            created_at: message.created_at,
        }
    }

    pub fn speaker(&self) -> &str {
        &self.speaker
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PromptMessage {
    pub id: i64,
    pub user_id: i64,
    pub speaker: String,
    pub message: String,
    pub created_at: i64,
}

impl PromptMessage {
    pub fn from_source(source: &SourceMessage) -> Self {
        let speaker = sanitize_context(&display_nickname(&source.speaker), SPEAKER_CHARS);
        Self {
            id: source.id,
            user_id: source.user_id,
            speaker: if speaker.is_empty() {
                format!("user:{}", source.user_id)
            } else {
                speaker
            },
            message: sanitize_context(&source.message, MESSAGE_CHARS),
            created_at: source.created_at,
        }
    }

    fn size_bound(&self) -> usize {
        let omitted = json_len(OMITTED_CONTENT);
        ENTRY_OVERHEAD
            .saturating_add(json_len(&self.speaker).max(omitted))
            .saturating_add(json_len(&self.message).max(omitted))
    }
}

fn bounded(value: &str, max_bytes: usize) -> String {
    let trimmed = value.trim();
    let end = trimmed.floor_char_boundary(max_bytes);
    let mut kept = trimmed[..end].to_owned();
    if end < trimmed.len() {
        kept.push_str(TRUNCATION_MARK);
    }
    kept
}

fn json_len(value: &str) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |encoded| encoded.len())
}

pub fn prompt_messages_json(messages: &[PromptMessage]) -> String {
    if messages.is_empty() {
        return "[]".to_owned();
    }
    serde_json::to_string_pretty(messages).expect("prompt messages serialize to JSON")
}

pub(in crate::chatstats) fn speaker_nicknames(
    members: &[MemberInfo],
    messages: &[RecentMessage],
) -> HashMap<i64, String> {
    let speakers: HashSet<i64> = messages.iter().map(|message| message.user_id).collect();
    let mut nicknames = HashMap::with_capacity(speakers.len());
    for member in members
        .iter()
        .filter(|member| speakers.contains(&member.user_id))
    {
        match member.nickname.as_deref().map(str::trim) {
            Some(nickname) if !nickname.is_empty() => {
                nicknames.insert(member.user_id, nickname.to_owned());
            }
            _ => {}
        }
    }
    nicknames
}

pub(super) fn source_messages(
    messages: &[RecentMessage],
    nicknames: &HashMap<i64, String>,
) -> Vec<SourceMessage> {
    messages
        .iter()
        .map(|message| match nicknames.get(&message.user_id) {
            Some(nickname) => SourceMessage::from_recent(message, nickname),
            None => SourceMessage::from_recent(message, &format!("user:{}", message.user_id)),
        })
        .collect()
}

pub(super) struct Candidate {
    pub(super) source: SourceMessage,
    pub(super) entry: PromptMessage,
}

pub(super) fn newest_within_budget(sources: Vec<SourceMessage>) -> (Vec<Candidate>, usize) {
    let total = sources.len();
    let mut used = ARRAY_OVERHEAD;
    let mut kept: Vec<Candidate> = Vec::new();
    for source in sources.into_iter().rev() {
        let entry = PromptMessage::from_source(&source);
        used = used.saturating_add(entry.size_bound());
        if used > MAX_PROMPT_MESSAGES_BYTES {
            break;
        }
        kept.push(Candidate { source, entry });
    }
    kept.reverse();
    let dropped = total - kept.len();
    (kept, dropped)
}
