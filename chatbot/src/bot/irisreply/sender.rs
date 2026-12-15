use iris_client::{ReplyFile, ReplyPayload};
use tokio_util::bytes::Bytes;

use super::DeliveryOutcome;
use super::delivery::Delivery;
use super::failure::{DeliveryError, ReplyKind};
use super::identity::batch_client_request_id;
use super::policy::{PollPolicy, RetryPolicy};
use super::reply::{TextReply, file_meta, image_options};
use super::transport::{ReplyTransport, TransportError};
use crate::bot::types::{FileReplyCommand, Handoff, ImageReplyCommand, ReplySender};
use crate::platform::observability::deliverylatency::Tracker;

#[derive(Clone, Debug)]
pub struct Sender<T> {
    transport: T,
    retry: RetryPolicy,
    text_poll: PollPolicy,
    image_poll: PollPolicy,
}

fn conflict_as_outcome(
    result: Result<DeliveryOutcome, DeliveryError>,
) -> Result<DeliveryOutcome, DeliveryError> {
    match result {
        Err(DeliveryError::Conflict(_)) => Ok(DeliveryOutcome::Conflict),
        other => other,
    }
}

impl<T> Sender<T> {
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            retry: RetryPolicy::DEFAULT,
            text_poll: PollPolicy::TEXT,
            image_poll: PollPolicy::IMAGE,
        }
    }

    #[must_use]
    pub const fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    #[must_use]
    pub const fn with_poll(mut self, text: PollPolicy, image: PollPolicy) -> Self {
        self.text_poll = text;
        self.image_poll = image;
        self
    }

    pub const fn transport(&self) -> &T {
        &self.transport
    }
}

impl<T: ReplyTransport> Sender<T> {
    pub async fn send_text<'a>(
        &self,
        handoff: impl Into<Handoff<'a, &'a TextReply>>,
        tracker: Option<&Tracker>,
    ) -> Result<DeliveryOutcome, DeliveryError> {
        let Handoff {
            command: reply,
            guard,
        } = handoff.into();
        let options = reply.options();
        let payload = if reply.rich_text() {
            ReplyPayload::rich_text(reply.body(), &options.mentions)
        } else {
            ReplyPayload::text(reply.body(), &options.mentions)
        };
        let delivery = Delivery {
            transport: &self.transport,
            guard,
            room: reply.room_id(),
            payload,
            meta: &options.meta,
            kind: ReplyKind::Message,
            poll: self.text_poll,
            tracker,
        };
        conflict_as_outcome(delivery.run(self.retry).await)
    }

    pub async fn send_file<'a>(
        &self,
        handoff: impl Into<Handoff<'a, FileReplyCommand>>,
        tracker: Option<&Tracker>,
    ) -> Result<DeliveryOutcome, DeliveryError> {
        let Handoff { command, guard } = handoff.into();
        let meta = file_meta(&command.thread_id, &command.client_request_id);
        if meta.client_request_id.is_none() {
            return Err(DeliveryError::MissingClientRequestId);
        }
        let file = ReplyFile::new(command.file_name, command.content_type, command.data)
            .map_err(|error| DeliveryError::Admission(TransportError::from(error)))?;
        let delivery = Delivery {
            transport: &self.transport,
            guard,
            room: &command.room_id,
            payload: ReplyPayload::file(&file),
            meta: &meta,
            kind: ReplyKind::File,
            poll: self.text_poll,
            tracker,
        };
        conflict_as_outcome(delivery.run(self.retry).await)
    }

    pub async fn send_image<'a>(
        &self,
        handoff: impl Into<Handoff<'a, &'a ImageReplyCommand>>,
        tracker: Option<&Tracker>,
    ) -> Result<(), DeliveryError> {
        let Handoff { command, guard } = handoff.into();
        let options = image_options(
            &command.thread_id,
            &command.client_request_id,
            &command.mime_type,
        )
        .map_err(|error| DeliveryError::Admission(TransportError::from(error)))?;
        let delivery = Delivery {
            transport: &self.transport,
            guard,
            room: &command.room_id,
            payload: ReplyPayload::image(command.image_data.clone(), options.content_type.clone()),
            meta: &options.meta,
            kind: ReplyKind::Image,
            poll: self.image_poll,
            tracker,
        };
        delivery.run(self.retry).await.map(drop)
    }

    pub async fn send_images<'a, C: AsRef<[ImageReplyCommand]> + ?Sized + 'a>(
        &self,
        handoff: impl Into<Handoff<'a, &'a C>>,
        tracker: Option<&Tracker>,
    ) -> Result<(), DeliveryError> {
        let Handoff {
            command: commands,
            guard,
        } = handoff.into();
        let commands = commands.as_ref();
        let (first, rest) = match commands {
            [] => return Ok(()),
            [single] => {
                let handoff = Handoff {
                    command: single,
                    guard,
                };
                return self.send_image(handoff, tracker).await;
            }
            [first, rest @ ..] => (first, rest),
        };
        let same_target = |command: &ImageReplyCommand| {
            command.room_id == first.room_id && command.thread_id.trim() == first.thread_id.trim()
        };
        if !rest.iter().all(same_target) {
            return Err(DeliveryError::MixedImageBatch);
        }
        let images: Vec<Bytes> = commands
            .iter()
            .map(|command| command.image_data.clone())
            .collect();
        let options = image_options(
            &first.thread_id,
            batch_client_request_id(commands)
                .as_deref()
                .unwrap_or_default(),
            "",
        )
        .map_err(|error| DeliveryError::Admission(TransportError::from(error)))?;
        let delivery = Delivery {
            transport: &self.transport,
            guard,
            room: &first.room_id,
            payload: ReplyPayload::multiple_images(&images),
            meta: &options.meta,
            kind: ReplyKind::Image,
            poll: self.image_poll,
            tracker,
        };
        delivery.run(self.retry).await.map(drop)
    }
}

impl<T: ReplyTransport> ReplySender for Sender<T> {
    type Error = DeliveryError;

    async fn send_image_reply(&self, command: ImageReplyCommand) -> Result<(), DeliveryError> {
        self.send_image(&command, None).await
    }

    async fn send_guarded_image(
        &self,
        handoff: Handoff<'_, ImageReplyCommand>,
    ) -> Option<Result<(), DeliveryError>> {
        let result = self
            .send_image(
                Handoff {
                    command: &handoff.command,
                    guard: handoff.guard,
                },
                None,
            )
            .await;
        match result {
            Err(DeliveryError::Admission(error)) if error.is_handoff_denied() => None,
            outcome => Some(outcome),
        }
    }
}
