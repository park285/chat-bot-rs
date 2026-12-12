use std::sync::Arc;
use std::time::Instant;

use crate::bot::emoticon::{Emoticons, Request, Response, SelectedImage, StoredDelivery};
use crate::bot::irisreply::{DeliveryError, ReplyTransport};
use crate::bot::parse::EmoticonCommand;
use crate::bot::service::reply::Replies;
use crate::bot::service::scope::{Attribution, ReplyAttempt};
use crate::bot::types::{ImageReplyCommand, MessageContext, PolicyReplier, ReplyPolicy};
use crate::inbox::Outcome;
use crate::platform::digest::log_ref;

const SEND_UNKNOWN: &str =
    "이모티콘 전송 결과를 확인하지 못했습니다. 중복 전송을 피하기 위해 다시 보내지 않습니다.";
const SEND_FAILED: &str = "이모티콘을 전송하지 못했습니다. 잠시 후 다시 시도해주세요.";

pub fn root_context(meta: &MessageContext) -> MessageContext {
    MessageContext {
        thread_id: String::new(),
        thread_scope: 0,
        thread_from_chat_log_graft: false,
        thread_replies: Some(false),
        ..meta.clone()
    }
}

const fn policy(failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy::new(failure_log)
}

pub async fn emoticon<T>(
    replies: &Replies<T>,
    emoticons: &Arc<Emoticons>,
    meta: &MessageContext,
    command: EmoticonCommand<'_>,
) -> bool
where
    T: ReplyTransport + Send + Sync,
{
    let meta = root_context(meta);
    match emoticons.store().load_delivery(&meta).await {
        Ok(Some(delivery)) => return deliver(replies, emoticons, &meta, delivery).await,
        Ok(None) => {}
        Err(error) => {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "load_emoticon_delivery_failed"
            );
            Attribution::report(Outcome::Unknown);
            return false;
        }
    }
    let request = Request {
        pack: command.pack,
        query: command.query().to_owned(),
        sub_arg: command.sub_arg(),
        room: meta.room_id.clone(),
        user: meta.user_id.clone(),
        at: Instant::now(),
    };
    match emoticons.respond(&request).await {
        Response::Text(reply) => {
            replies
                .send_reply_with_policy(&meta, &reply.text, policy(reply.failure_log))
                .await
        }
        Response::Image(image) => send_image(replies, emoticons, &meta, &image).await,
    }
}

async fn send_image<T>(
    replies: &Replies<T>,
    emoticons: &Emoticons,
    meta: &MessageContext,
    image: &SelectedImage,
) -> bool
where
    T: ReplyTransport + Send + Sync,
{
    match emoticons.store().prepare_delivery(meta, image).await {
        Ok(delivery) => deliver(replies, emoticons, meta, delivery).await,
        Err(error) => {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "prepare_emoticon_delivery_failed"
            );
            Attribution::report(Outcome::Unknown);
            false
        }
    }
}

async fn deliver<T: ReplyTransport + Send + Sync>(
    replies: &Replies<T>,
    emoticons: &Emoticons,
    meta: &MessageContext,
    delivery: StoredDelivery,
) -> bool {
    let outcome = match delivery {
        StoredDelivery::Prepared(command) => {
            return send_prepared(replies, emoticons, meta, &command).await;
        }
        StoredDelivery::Delivered => Outcome::Success,
        StoredDelivery::Unknown => Outcome::Unknown,
        StoredDelivery::Failed => Outcome::Permanent,
    };
    Attribution::report(outcome);
    outcome == Outcome::Success
}

async fn send_prepared<T>(
    replies: &Replies<T>,
    emoticons: &Emoticons,
    meta: &MessageContext,
    command: &ImageReplyCommand,
) -> bool
where
    T: ReplyTransport + Send + Sync,
{
    let attempt = ReplyAttempt::start();
    let result = replies.sender().send_image(command, None).await;
    let outcome = result
        .as_ref()
        .err()
        .map_or(Outcome::Success, delivery_outcome);
    let outcome = match record_send(emoticons, meta, outcome).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "settle_emoticon_delivery_failed"
            );
            attempt.finish(Outcome::Unknown);
            return false;
        }
    };
    attempt.finish(outcome);
    if outcome == Outcome::Success {
        return true;
    }
    let Err(error) = result else {
        return false;
    };
    tracing::error!(
        room = %meta.room_id,
        user_id = %log_ref(&meta.user_id),
        error = &error as &(dyn std::error::Error + 'static),
        "send_emoticon_image_failed"
    );
    replies
        .send_reply_with_policy(
            meta,
            if outcome == Outcome::Unknown {
                SEND_UNKNOWN
            } else {
                SEND_FAILED
            },
            policy("send_emoticon_send_error_failed"),
        )
        .await
}

fn delivery_outcome(error: &DeliveryError) -> Outcome {
    match error {
        DeliveryError::Admission(error) if error.is_not_sent() && error.is_retryable() => {
            Outcome::Failed
        }
        DeliveryError::Conflict(error) if error.is_pre_handoff_conflict() => Outcome::Failed,
        DeliveryError::Failed { .. } | DeliveryError::NotAccepted { .. } => Outcome::Failed,
        DeliveryError::Admission(error) | DeliveryError::Conflict(error)
            if error.is_permanent() =>
        {
            Outcome::Permanent
        }
        DeliveryError::RoomNotJoined(_)
        | DeliveryError::MissingClientRequestId
        | DeliveryError::MixedImageBatch => Outcome::Permanent,
        _ => Outcome::Unknown,
    }
}

async fn record_send(
    emoticons: &Emoticons,
    meta: &MessageContext,
    outcome: Outcome,
) -> Result<Outcome, crate::bot::emoticon::Error> {
    let state = match outcome {
        Outcome::Success => "handoff_completed",
        Outcome::Permanent => "failed",
        Outcome::Unknown => "outcome_unknown",
        _ => "prepared",
    };
    Ok(
        match emoticons.store().settle_delivery(meta, state).await? {
            StoredDelivery::Prepared(_) => outcome,
            StoredDelivery::Delivered => Outcome::Success,
            StoredDelivery::Unknown => Outcome::Unknown,
            StoredDelivery::Failed => Outcome::Permanent,
        },
    )
}
