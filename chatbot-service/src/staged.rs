use chatbot_features::artifact::{Format, Prepared};
use chatbot_features::irisreply::{
    Confirmed, Delivery, DeliveryError, DeliveryOutcome, ReplyTransport, TextReply, Unconfirmed,
    client_request_id_for_canonical,
};
use chatbot_features::types::{
    FileReplyCommand, MarkdownReplyCommand, MessageContext, ReplyAddress, ReplyCommand, ReplyTarget,
};
use chatbot_features::usage::{Content, Reply};
use chatbot_platform::observability::Event;
use chatbot_platform::observability::deliverylatency::Tracker;
use chatbot_platform::observability::labels::{ArtifactFormat, ArtifactStatus};
use thiserror::Error;

use chatbot_platform::offload::{Canceled, Offload};

use super::mention::mentioned_answer_target;
use super::reply::Replies;
use super::scope::ReplyGuard;
use super::split::split_reply_text;

const PLAIN_TEXT_CONTENT_TYPE: &str = "text/plain";
const REJECTED_EXTENSIONS: [&str; 3] = [".py", ".sh", ".js"];

#[derive(Clone, Copy, Default)]
pub struct Outgoing<'a> {
    pub mention: bool,
    pub latency: Option<&'a Tracker>,
}

#[derive(Clone, Copy)]
struct Dispatch<'a> {
    target: ReplyTarget<'a>,
    open_chat: bool,
    attempt: &'a ReplyGuard<'a>,
    latency: Option<&'a Tracker>,
}

static SPLITS: Offload = Offload::new(32 << 10, 2);

pub async fn split_off_runtime(text: &str) -> Result<Vec<String>, Canceled> {
    if SPLITS.fits_inline(text.len()) {
        return Ok(split_reply_text(text));
    }
    let owned = text.to_owned();
    SPLITS.try_run(move || split_reply_text(&owned)).await
}

fn classify(result: &Result<DeliveryOutcome, DeliveryError>) -> Delivery {
    match result {
        Ok(outcome) => Confirmed::of(*outcome).ok_or(Unconfirmed::Conflict),
        Err(error) => Err(error.into()),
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
    client_request_id_for_canonical(&reply.canonical_message_id, "answer-part", index)
        .unwrap_or_default()
}

impl<T: ReplyTransport> Replies<T> {
    pub async fn deliver_staged(
        &self,
        meta: &MessageContext,
        reply: &Reply,
        outgoing: Outgoing<'_>,
    ) -> Delivery {
        if !reply.matches_claim(meta) {
            return Err(Unconfirmed::NotSent);
        }
        let attempt = ReplyGuard::pending(Some(meta));
        let dispatch = Dispatch {
            target: meta.reply_target(),
            open_chat: meta.is_open_chat(),
            attempt: &attempt,
            latency: outgoing.latency,
        };
        let result = match &reply.content {
            Content::Notice => self.deliver_notice(dispatch, reply).await,
            Content::Answer(answer) => match &answer.artifact {
                Some(artifact) => self.deliver_artifact(dispatch, reply, artifact).await,
                None => self.deliver_answer(dispatch, reply, outgoing.mention).await,
            },
        };
        attempt.disarm();
        result
    }

    async fn deliver_notice(&self, dispatch: Dispatch<'_>, reply: &Reply) -> Delivery {
        let command = ReplyCommand {
            room_id: reply.room_id.clone(),
            message: reply.reply_text.clone(),
            client_request_id: reply.client_request_id.clone(),
            thread_id: reply.thread_id.clone(),
            mention: None,
        };
        let result = self
            .sender()
            .send_text(
                dispatch.attempt.handoff(&TextReply::plain(&command)),
                dispatch.latency,
            )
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
        dispatch: Dispatch<'_>,
        reply: &Reply,
        mention: bool,
    ) -> Delivery {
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
                    .then(|| mentioned_answer_target(&dispatch.target, part))
                    .flatten(),
                open_chat: dispatch.open_chat,
                plaintext: !reply.rich_text,
            };
            let delivered = self.deliver_part(dispatch, &command).await;
            if index > 0 && delivered.is_err() {
                return Err(Unconfirmed::Unknown);
            }
            match delivered? {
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
        dispatch: Dispatch<'_>,
        command: &MarkdownReplyCommand,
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
        let result = self
            .sender()
            .send_text(dispatch.attempt.handoff(&reply), dispatch.latency)
            .await;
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
        dispatch: Dispatch<'_>,
        reply: &Reply,
        artifact: &Prepared,
    ) -> Delivery {
        let companion = companion_notice(reply);
        let has_companion = !reply.reply_text.trim().is_empty();
        if has_companion && companion.client_request_id.is_empty() {
            self.metrics().count(Event::BotReplyFailure);
            tracing::error!(room = %reply.room_id, "send_artifact_companion_identity_missing");
            return Err(Unconfirmed::Unknown);
        }
        let result = self.send_artifact_file(dispatch, reply, artifact).await;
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
            return Err(undelivered);
        }
        if !has_companion {
            self.metrics().count(Event::BotAnswerReply);
            return file;
        }
        let text = self
            .deliver_answer(dispatch, &companion, false)
            .await
            .map_err(|_| Unconfirmed::Unknown)?;
        Ok(file.map_or(text, |file| file.either_fresh(text)))
    }

    async fn send_artifact_file(
        &self,
        dispatch: Dispatch<'_>,
        reply: &Reply,
        artifact: &Prepared,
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
        self.sender()
            .send_file(dispatch.attempt.handoff(command), dispatch.latency)
            .await
    }
}

fn companion_notice(reply: &Reply) -> Reply {
    Reply {
        canonical_message_id: reply.canonical_message_id.clone(),
        user_id: reply.user_id.clone(),
        room_id: reply.room_id.clone(),
        thread_id: reply.thread_id.clone(),
        thread_scope: reply.thread_scope,
        client_request_id: client_request_id_for_canonical(
            &reply.canonical_message_id,
            "artifact-summary",
            0,
        )
        .unwrap_or_default(),
        rich_text: reply.rich_text,
        reply_text: reply.reply_text.clone(),
        content: Content::Notice,
    }
}

#[derive(Debug, Error)]
enum PartFailure {
    #[error("reply part client request id requires a canonical message id")]
    MissingRequestId,
    #[error("delivery was not confirmed")]
    NotConfirmed,
}
