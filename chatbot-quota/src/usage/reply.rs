use std::str::FromStr;

use sqlitedb::rusqlite::{self, Row};

use super::error::Error;
use chatbot_features::artifact::{self, Format, Prepared};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub total: u64,
    pub cached_input: u64,
    pub reasoning_output: u64,
}

impl Tokens {
    pub const fn billable(self) -> Option<u64> {
        if self.total > 0 {
            Some(self.total)
        } else {
            self.input.checked_add(self.output)
        }
    }

    fn columns(self) -> Result<[i64; 5], Error> {
        let column = |value: u64| {
            i64::try_from(value).map_err(|_| Error::Invalid("token count exceeds the stored range"))
        };
        Ok([
            column(self.input)?,
            column(self.output)?,
            column(self.total)?,
            column(self.cached_input)?,
            column(self.reasoning_output)?,
        ])
    }

    pub(super) fn from_columns(columns: [i64; 5]) -> Result<Self, Error> {
        let [input, output, total, cached_input, reasoning_output] = columns
            .map(|value| u64::try_from(value).map_err(|_| Error::Corrupt("negative token count")));
        Ok(Self {
            input: input?,
            output: output?,
            total: total?,
            cached_input: cached_input?,
            reasoning_output: reasoning_output?,
        })
    }
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub storage_text: String,
    pub artifact: Option<Prepared>,
    pub tokens: Tokens,
    pub model: String,
    pub active_session_id: String,
    pub session_thread_id: String,
    pub persona: String,
    pub image_prompt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Answer(Box<Answer>),
    Notice,
}

impl Content {
    const fn kind(&self) -> &'static str {
        match self {
            Self::Answer(_) => "answer",
            Self::Notice => "notice",
        }
    }

    pub fn answer(&self) -> Option<&Answer> {
        match self {
            Self::Answer(answer) => Some(answer.as_ref()),
            Self::Notice => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub canonical_message_id: String,
    pub user_id: String,
    pub room_id: String,
    pub thread_id: String,
    pub thread_scope: i64,
    pub client_request_id: String,
    pub rich_text: bool,
    pub reply_text: String,
    pub content: Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyState {
    Staged,
    Delivered,
    Blocked,
    Finalized,
    Canceled,
}

impl ReplyState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Delivered => "delivered",
            Self::Blocked => "blocked",
            Self::Finalized => "finalized",
            Self::Canceled => "canceled",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Blocked | Self::Finalized | Self::Canceled)
    }

    pub(super) fn parse(raw: &str) -> Result<Self, Error> {
        match raw {
            "staged" => Ok(Self::Staged),
            "delivered" => Ok(Self::Delivered),
            "blocked" => Ok(Self::Blocked),
            "finalized" => Ok(Self::Finalized),
            "canceled" => Ok(Self::Canceled),
            _ => Err(Error::Corrupt("unknown reply state")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReply {
    pub reply: Reply,
    pub state: ReplyState,
}

impl Reply {
    pub fn matches_claim(&self, meta: &chatbot_features::types::MessageContext) -> bool {
        meta.inbox_claim.is_none()
            || (self.canonical_message_id.trim() == meta.canonical_message_id.trim()
                && self.user_id.trim() == meta.user_id.trim()
                && self.room_id.trim() == meta.room_id.trim())
    }

    pub(super) fn normalized(mut self) -> Result<Self, Error> {
        for field in [
            &mut self.canonical_message_id,
            &mut self.user_id,
            &mut self.room_id,
            &mut self.thread_id,
            &mut self.client_request_id,
        ] {
            trim_in_place(field);
        }
        if let Content::Answer(answer) = &mut self.content {
            for field in [
                &mut answer.active_session_id,
                &mut answer.session_thread_id,
                &mut answer.model,
                &mut answer.persona,
            ] {
                trim_in_place(field);
            }
        }
        self.validate()?;
        Ok(self)
    }

    fn validate(&self) -> Result<(), Error> {
        let required = [
            &self.canonical_message_id,
            &self.user_id,
            &self.room_id,
            &self.client_request_id,
        ];
        if required.iter().any(|field| field.is_empty()) || self.reply_text.trim().is_empty() {
            return Err(Error::Invalid(
                "canonical identity, user id, reply target, request id, and reply text are required",
            ));
        }
        if self.thread_scope < 0 {
            return Err(Error::Invalid("thread scope must not be negative"));
        }
        if self
            .content
            .answer()
            .is_some_and(|answer| answer.tokens.billable().is_none())
        {
            return Err(Error::Invalid("token count overflow"));
        }
        Ok(())
    }

    pub(super) fn active_session_id(&self) -> &str {
        self.content
            .answer()
            .map_or("", |answer| answer.active_session_id.as_str())
    }

    pub(super) fn columns(&self) -> Result<Columns, Error> {
        let answer = self.content.answer();
        let artifact = answer.and_then(|answer| answer.artifact.as_ref());
        let tokens = answer.map_or_else(Tokens::default, |answer| answer.tokens);
        Ok(Columns {
            kind: self.content.kind(),
            storage_text: answer.map_or_else(String::new, |answer| answer.storage_text.clone()),
            artifact_format: artifact.map_or("", |prepared| prepared.format().as_str()),
            artifact_file_name: artifact
                .map_or_else(String::new, |prepared| prepared.file_name().to_owned()),
            artifact_content_type: artifact.map_or("", Prepared::content_type),
            artifact_content: artifact
                .map_or_else(Vec::new, |prepared| prepared.content().to_vec()),
            tokens: tokens.columns()?,
            model: answer.map_or_else(String::new, |answer| answer.model.clone()),
            active_session_id: answer
                .map_or_else(String::new, |answer| answer.active_session_id.clone()),
            session_thread_id: answer
                .map_or_else(String::new, |answer| answer.session_thread_id.clone()),
            image_prompt: answer.is_some_and(|answer| answer.image_prompt),
            persona: answer.map_or_else(String::new, |answer| answer.persona.clone()),
        })
    }
}

pub(super) struct Columns {
    pub kind: &'static str,
    pub storage_text: String,
    pub artifact_format: &'static str,
    pub artifact_file_name: String,
    pub artifact_content_type: &'static str,
    pub artifact_content: Vec<u8>,
    pub tokens: [i64; 5],
    pub model: String,
    pub active_session_id: String,
    pub session_thread_id: String,
    pub persona: String,
    pub image_prompt: bool,
}

fn trim_in_place(field: &mut String) {
    let trimmed = field.trim();
    if trimmed.len() != field.len() {
        *field = trimmed.to_owned();
    }
}

pub(super) struct StoredRow {
    canonical_message_id: String,
    user_id: String,
    room_id: String,
    thread_id: String,
    thread_scope: i64,
    client_request_id: String,
    reply_text: String,
    storage_text: String,
    artifact: [String; 3],
    artifact_content: Vec<u8>,
    tokens: [i64; 5],
    model: String,
    active_session_id: String,
    session_thread_id: String,
    kind: String,
    state: String,
    rich_text: bool,
    persona: String,
    image_prompt: bool,
}

impl StoredRow {
    pub(super) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            canonical_message_id: row.get(0)?,
            user_id: row.get(1)?,
            room_id: row.get(2)?,
            thread_id: row.get(3)?,
            thread_scope: row.get(4)?,
            client_request_id: row.get(5)?,
            reply_text: row.get(6)?,
            storage_text: row.get(7)?,
            artifact: [row.get(8)?, row.get(9)?, row.get(10)?],
            artifact_content: row.get(11)?,
            tokens: [
                row.get(12)?,
                row.get(13)?,
                row.get(14)?,
                row.get(15)?,
                row.get(16)?,
            ],
            model: row.get(17)?,
            active_session_id: row.get(18)?,
            session_thread_id: row.get(19)?,
            kind: row.get(20)?,
            state: row.get(21)?,
            rich_text: row.get(22)?,
            persona: row.get(23)?,
            image_prompt: row.get(24)?,
        })
    }

    pub(super) fn into_stored(self) -> Result<StoredReply, Error> {
        let state = ReplyState::parse(self.state.trim())?;
        let content = match self.kind.trim() {
            "notice" => Content::Notice,
            "answer" => Content::Answer(Box::new(Answer {
                artifact: restored_artifact(&self.artifact, &self.artifact_content)?,
                tokens: Tokens::from_columns(self.tokens)?,
                storage_text: self.storage_text,
                model: self.model,
                active_session_id: self.active_session_id,
                session_thread_id: self.session_thread_id,
                persona: self.persona,
                image_prompt: self.image_prompt,
            })),
            _ => return Err(Error::Corrupt("unknown reply kind")),
        };
        Ok(StoredReply {
            reply: Reply {
                canonical_message_id: self.canonical_message_id,
                user_id: self.user_id,
                room_id: self.room_id,
                thread_id: self.thread_id,
                thread_scope: self.thread_scope,
                client_request_id: self.client_request_id,
                rich_text: self.rich_text,
                reply_text: self.reply_text,
                content,
            },
            state,
        })
    }
}

fn restored_artifact(fields: &[String; 3], content: &[u8]) -> Result<Option<Prepared>, Error> {
    let [format, file_name, content_type] = fields;
    if format.is_empty() {
        return Ok(None);
    }
    let format = Format::from_str(format).map_err(Error::Artifact)?;
    artifact::restore(format, file_name, content_type, content)
        .map(Some)
        .map_err(Error::Artifact)
}
