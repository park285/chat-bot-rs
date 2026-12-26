use std::sync::Arc;
use std::time::Instant;

use chatbot_emoticon::parse::EmoticonCommand;
use chatbot_emoticon::{DeliverySettlement, Emoticons, Request, Response, StoredDelivery};
use chatbot_features::irisreply::{ReplyTransport, TextReply, client_request_id};
use chatbot_features::types::{ImageReplyCommand, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_inbox::Outcome;
use chatbot_platform::digest::log_ref;

use crate::reply::{Replies, confirmed, delivery_outcome, reply_command};
use crate::scope::{Attribution, ReplyGuard};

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
            Attribution::report(Outcome::Failed);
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
    answer(replies, emoticons, &meta, &request).await
}

async fn answer<T>(
    replies: &Replies<T>,
    emoticons: &Emoticons,
    meta: &MessageContext,
    request: &Request,
) -> bool
where
    T: ReplyTransport + Send + Sync,
{
    let image = match emoticons.respond(request).await {
        Response::Text(reply) => {
            return replies
                .send_reply_with_policy(meta, &reply.text, policy(reply.failure_log))
                .await;
        }
        Response::Image(image) => image,
    };
    match emoticons.store().prepare_delivery(meta, &image).await {
        Ok(delivery) => deliver(replies, emoticons, meta, delivery).await,
        Err(error) => {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "prepare_emoticon_delivery_failed"
            );
            emoticons.release_unsent_image(request);
            Attribution::report(Outcome::Failed);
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
    let attempt = ReplyGuard::pending(Some(meta));
    let result = replies
        .sender()
        .send_image(attempt.handoff(command), None)
        .await;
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
    let (notice_text, notice_phase) = failure_notice(outcome);
    let mut notice = reply_command(meta, notice_text);
    notice.client_request_id = client_request_id(meta, notice_phase, 0).unwrap_or_default();
    let notice_result = confirmed(
        replies
            .sender()
            .send_text(meta.handoff(&TextReply::plain(&notice)), None)
            .await,
    );
    replies.settle(
        notice_result,
        meta,
        policy("send_emoticon_send_error_failed"),
    )
}

fn failure_notice(outcome: Outcome) -> (&'static str, &'static str) {
    if outcome == Outcome::Unknown {
        (SEND_UNKNOWN, "emoticon_send_unknown")
    } else {
        (SEND_FAILED, "emoticon_send_failed")
    }
}

async fn record_send(
    emoticons: &Emoticons,
    meta: &MessageContext,
    outcome: Outcome,
) -> Result<Outcome, chatbot_emoticon::Error> {
    let settlement = match outcome {
        Outcome::Success => DeliverySettlement::Delivered,
        Outcome::Permanent => DeliverySettlement::Failed,
        Outcome::Unknown => DeliverySettlement::Unknown,
        Outcome::Rejected
        | Outcome::Stale
        | Outcome::Panic
        | Outcome::Shutdown
        | Outcome::Timeout
        | Outcome::Canceled
        | Outcome::Failed => DeliverySettlement::Retry,
    };
    Ok(
        match emoticons.store().settle_delivery(meta, settlement).await? {
            StoredDelivery::Prepared(_) => outcome,
            StoredDelivery::Delivered => Outcome::Success,
            StoredDelivery::Unknown => Outcome::Unknown,
            StoredDelivery::Failed => Outcome::Permanent,
        },
    )
}
