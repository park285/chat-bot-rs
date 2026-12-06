use std::sync::Arc;
use std::time::Instant;

use tokio_util::bytes::Bytes;

use crate::bot::emoticon::{Emoticons, Request, Response, SelectedImage};
use crate::bot::irisreply::{ReplyTransport, image_reply_command};
use crate::bot::parse::EmoticonCommand;
use crate::bot::service::offload::Offload;
use crate::bot::service::reply::Replies;
use crate::bot::types::{MessageContext, PolicyReplier, ReplyPolicy};
use crate::platform::digest::log_ref;

const SEND_FAILED: &str = "이모티콘을 전송하지 못했습니다. 잠시 후 다시 시도해주세요.";

static EMOTICON_WORK: Offload = Offload::new(0, 4);

pub fn root_context(meta: &MessageContext) -> MessageContext {
    MessageContext {
        thread_id: String::new(),
        thread_scope: 0,
        thread_from_chat_log_graft: false,
        thread_replies: Some(false),
        ..meta.clone()
    }
}

fn policy(failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy {
        failure_log,
        ..ReplyPolicy::default()
    }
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
    let request = Request {
        pack: command.pack,
        query: command.query().to_owned(),
        sub_arg: command.sub_arg(),
        room: meta.room_id.clone(),
        user: meta.user_id.clone(),
        at: Instant::now(),
    };
    let emoticons = Arc::clone(emoticons);
    match EMOTICON_WORK
        .try_run(move || emoticons.respond(&request))
        .await
    {
        Ok(Response::Text(reply)) => {
            replies
                .send_reply_with_policy(&meta, &reply.text, policy(reply.failure_log))
                .await
        }
        Ok(Response::Image(image)) => send_image(replies, &meta, &image).await,
        Err(_) => {
            tracing::warn!(room = %meta.room_id, "emoticon_offload_canceled");
            false
        }
    }
}

async fn send_image<T>(replies: &Replies<T>, meta: &MessageContext, image: &SelectedImage) -> bool
where
    T: ReplyTransport + Send + Sync,
{
    let data = Bytes::from_owner(Arc::clone(&image.data));
    let command = image_reply_command(meta, data, image.content_type.to_owned());
    let Err(error) = replies.sender().send_image(&command, None).await else {
        return true;
    };
    tracing::error!(
        pack = %image.pack,
        room = %meta.room_id,
        user_id = %log_ref(&meta.user_id),
        error = &error as &(dyn std::error::Error + 'static),
        "send_emoticon_image_failed"
    );
    replies
        .send_reply_with_policy(meta, SEND_FAILED, policy("send_emoticon_send_error_failed"))
        .await
}
