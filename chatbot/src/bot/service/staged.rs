use std::fmt;

use crate::bot::answer::deliverylatency::Tracker;
use crate::bot::artifact::{Format, Prepared};
use crate::bot::irisreply::{
    DeliveryError, DeliveryOutcome, ReplyTransport, TextReply, client_request_id,
};
use crate::bot::types::{FileReplyCommand, MarkdownReplyCommand, MessageContext, ReplyCommand};
use crate::bot::usage::{Content, Reply};
use crate::platform::observability::Event;
use crate::platform::observability::labels::{ArtifactFormat, ArtifactStatus};

use super::mention::mentioned_answer_target;
use super::offload::{Canceled, Offload};
use super::reply::Replies;
use super::split::split_reply_text;

const PLAIN_TEXT_CONTENT_TYPE: &str = "text/plain";
const REJECTED_EXTENSIONS: [&str; 3] = [".py", ".sh", ".js"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Confirmed {
    Fresh,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unconfirmed {
    Conflict,
    Unknown,
}

pub type Delivery = Result<Confirmed, Unconfirmed>;

#[derive(Clone, Copy, Default)]
pub struct Outgoing<'a> {
    pub mention: bool,
    pub latency: Option<&'a Tracker>,
}

impl<'a> Outgoing<'a> {
    const fn plain(latency: Option<&'a Tracker>) -> Self {
        Self {
            mention: false,
            latency,
        }
    }
}

static SPLITS: Offload = Offload::new(32 << 10, 2);

pub async fn split_off_runtime(text: &str) -> Result<Vec<String>, Canceled> {
    if SPLITS.fits_inline(text.len()) {
        return Ok(split_reply_text(text));
    }
    let owned = text.to_owned();
    SPLITS.try_run(move || split_reply_text(&owned)).await
}

impl Confirmed {
    const fn of(outcome: DeliveryOutcome) -> Option<Self> {
        match outcome {
            DeliveryOutcome::Fresh => Some(Self::Fresh),
            DeliveryOutcome::Duplicate => Some(Self::Duplicate),
            DeliveryOutcome::Conflict => None,
        }
    }

    const fn either_fresh(self, other: Self) -> Self {
        match (self, other) {
            (Self::Duplicate, Self::Duplicate) => Self::Duplicate,
            _ => Self::Fresh,
        }
    }
}

fn classify(result: &Result<DeliveryOutcome, DeliveryError>) -> Delivery {
    match result {
        Ok(outcome) => Confirmed::of(*outcome).ok_or(Unconfirmed::Conflict),
        Err(_) => Err(Unconfirmed::Unknown),
    }
}

const fn outcome_label(result: &Result<DeliveryOutcome, DeliveryError>) -> &'static str {
    match result {
        Ok(outcome) => outcome.as_str(),
        Err(_) => "unknown",
    }
}

pub fn deliverable_file(file_name: &str, content_type: &str) -> (String, String) {
    let base = file_name.rsplit('/').next().unwrap_or_default();
    let extension = base.rfind('.').map_or("", |dot| &base[dot..]);
    if REJECTED_EXTENSIONS
        .iter()
        .any(|rejected| rejected.eq_ignore_ascii_case(extension))
    {
        return (
            format!("{file_name}.txt"),
            PLAIN_TEXT_CONTENT_TYPE.to_owned(),
        );
    }
    (file_name.to_owned(), content_type.to_owned())
}

const fn artifact_format(format: Format) -> ArtifactFormat {
    match format {
        Format::Html => ArtifactFormat::Html,
        Format::Txt => ArtifactFormat::Txt,
        Format::Csv => ArtifactFormat::Csv,
        Format::Code => ArtifactFormat::Code,
    }
}

const fn artifact_status(result: &Result<DeliveryOutcome, DeliveryError>) -> ArtifactStatus {
    match result {
        Ok(DeliveryOutcome::Fresh) => ArtifactStatus::Fresh,
        Ok(DeliveryOutcome::Duplicate) => ArtifactStatus::Duplicate,
        Ok(DeliveryOutcome::Conflict) => ArtifactStatus::Conflict,
        Err(_) => ArtifactStatus::Error,
    }
}

fn part_client_request_id(reply: &Reply, total: usize, index: usize) -> String {
    if total == 1 {
        return reply.client_request_id.clone();
    }
    let seed = MessageContext {
        canonical_message_id: reply.canonical_message_id.clone(),
        ..MessageContext::default()
    };
    client_request_id(&seed, "answer-part", index)
}

impl<T: ReplyTransport> Replies<T> {
    pub async fn deliver_staged(
        &self,
        meta: &MessageContext,
        reply: &Reply,
        outgoing: Outgoing<'_>,
    ) -> Delivery {
        match &reply.content {
            Content::Notice => self.deliver_notice(reply, outgoing.latency).await,
            Content::Answer(answer) => match &answer.artifact {
                Some(_) => self.deliver_artifact(meta, reply, outgoing.latency).await,
                None => self.deliver_answer(meta, reply, outgoing).await,
            },
        }
    }

    async fn deliver_notice(&self, reply: &Reply, latency: Option<&Tracker>) -> Delivery {
        let command = ReplyCommand {
            room_id: reply.room_id.clone(),
            message: reply.reply_text.clone(),
            client_request_id: reply.client_request_id.clone(),
            thread_id: reply.thread_id.clone(),
            mention: None,
        };
        let result = self
            .sender()
            .send_text(&TextReply::plain(&command), latency)
            .await;
        let delivery = classify(&result);
        if let Err(error) = &result {
            tracing::error!(
                room = %reply.room_id,
                client_request_id = %reply.client_request_id,
                delivery_outcome = outcome_label(&result),
                error = error as &(dyn std::error::Error + 'static),
                "send_question_notice_failed"
            );
        } else if delivery.is_err() {
            tracing::error!(
                room = %reply.room_id,
                client_request_id = %reply.client_request_id,
                delivery_outcome = outcome_label(&result),
                "send_question_notice_failed"
            );
        }
        delivery
    }

    async fn deliver_answer(
        &self,
        meta: &MessageContext,
        reply: &Reply,
        outgoing: Outgoing<'_>,
    ) -> Delivery {
        let Outgoing { mention, latency } = outgoing;
        let Ok(parts) = split_off_runtime(&reply.reply_text).await else {
            tracing::warn!(
                room = %reply.room_id,
                client_request_id = %reply.client_request_id,
                "split_reply_offload_canceled"
            );
            return Err(Unconfirmed::Unknown);
        };
        let mut fresh = false;
        for (index, part) in parts.iter().enumerate() {
            let command = MarkdownReplyCommand {
                room_id: reply.room_id.clone(),
                markdown: part.clone(),
                client_request_id: part_client_request_id(reply, parts.len(), index),
                thread_id: reply.thread_id.clone(),
                mention: (mention && index == 0)
                    .then(|| mentioned_answer_target(meta, part))
                    .flatten(),
                open_chat: meta.is_open_chat(),
                plaintext: !reply.rich_text,
            };
            match self.deliver_part(&command, latency).await? {
                Confirmed::Fresh => fresh = true,
                Confirmed::Duplicate => {}
            }
        }
        self.metrics().count(Event::BotAnswerReply);
        Ok(if fresh {
            Confirmed::Fresh
        } else {
            Confirmed::Duplicate
        })
    }

    async fn deliver_part(
        &self,
        command: &MarkdownReplyCommand,
        latency: Option<&Tracker>,
    ) -> Delivery {
        let failure = |outcome: &str, error: &(dyn std::error::Error + 'static)| {
            self.metrics().count(Event::BotReplyFailure);
            tracing::error!(
                room = %command.room_id,
                client_request_id = %command.client_request_id,
                delivery_outcome = outcome,
                error = error,
                "send_answer_failed"
            );
        };
        if command.client_request_id.is_empty() {
            failure("unknown", &PartFailure::MissingRequestId);
            return Err(Unconfirmed::Unknown);
        }
        let reply = match TextReply::render_markdown(command) {
            Ok(reply) => reply,
            Err(error) => {
                failure("unknown", &error);
                return Err(Unconfirmed::Unknown);
            }
        };
        let result = self.sender().send_text(&reply, latency).await;
        let delivery = classify(&result);
        match (&result, delivery) {
            (Err(error), _) => failure(outcome_label(&result), error),
            (Ok(_), Err(_)) => failure(outcome_label(&result), &PartFailure::NotConfirmed),
            (Ok(_), Ok(_)) => {}
        }
        delivery
    }

    async fn deliver_artifact(
        &self,
        meta: &MessageContext,
        reply: &Reply,
        latency: Option<&Tracker>,
    ) -> Delivery {
        let Some(artifact) = reply
            .content
            .answer()
            .and_then(|answer| answer.artifact.as_ref())
        else {
            return self
                .deliver_answer(meta, reply, Outgoing::plain(latency))
                .await;
        };
        let companion = companion_notice(reply);
        let has_companion = !reply.reply_text.trim().is_empty();
        if has_companion && companion.client_request_id.is_empty() {
            self.metrics().count(Event::BotReplyFailure);
            tracing::error!(room = %reply.room_id, "send_artifact_companion_identity_missing");
            return Err(Unconfirmed::Unknown);
        }
        let result = self.send_artifact_file(reply, artifact, latency).await;
        let format = artifact_format(artifact.format());
        self.metrics()
            .observe_artifact_delivery(format, artifact_status(&result));
        let file = classify(&result);
        if let Err(undelivered) = file {
            self.metrics().count(Event::BotReplyFailure);
            tracing::error!(
                room = %reply.room_id,
                client_request_id = %reply.client_request_id,
                delivery_outcome = outcome_label(&result),
                "send_artifact_failed"
            );
            if has_companion {
                let _companion = self
                    .deliver_answer(meta, &companion, Outgoing::plain(latency))
                    .await;
            }
            return Err(undelivered);
        }
        if !has_companion {
            self.metrics().count(Event::BotAnswerReply);
            return file;
        }
        let text = self
            .deliver_answer(meta, &companion, Outgoing::plain(latency))
            .await?;
        Ok(file.map_or(text, |file| file.either_fresh(text)))
    }

    async fn send_artifact_file(
        &self,
        reply: &Reply,
        artifact: &Prepared,
        latency: Option<&Tracker>,
    ) -> Result<DeliveryOutcome, DeliveryError> {
        let (file_name, content_type) =
            deliverable_file(artifact.file_name(), artifact.content_type());
        let command = FileReplyCommand {
            room_id: reply.room_id.clone(),
            file_name,
            content_type,
            data: artifact.content().to_vec(),
            client_request_id: reply.client_request_id.clone(),
            thread_id: reply.thread_id.clone(),
        };
        self.sender().send_file(command, latency).await
    }
}

fn companion_notice(reply: &Reply) -> Reply {
    let summary_seed = MessageContext {
        canonical_message_id: reply.canonical_message_id.clone(),
        ..MessageContext::default()
    };
    Reply {
        canonical_message_id: reply.canonical_message_id.clone(),
        user_id: reply.user_id.clone(),
        room_id: reply.room_id.clone(),
        thread_id: reply.thread_id.clone(),
        thread_scope: reply.thread_scope,
        client_request_id: client_request_id(&summary_seed, "artifact-summary", 0),
        rich_text: reply.rich_text,
        reply_text: reply.reply_text.clone(),
        content: Content::Notice,
    }
}

#[derive(Debug)]
enum PartFailure {
    MissingRequestId,
    NotConfirmed,
}

impl fmt::Display for PartFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingRequestId => {
                "reply part client request id requires a canonical message id"
            }
            Self::NotConfirmed => "delivery was not confirmed",
        })
    }
}

impl std::error::Error for PartFailure {}
