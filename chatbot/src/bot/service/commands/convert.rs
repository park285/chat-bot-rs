use crate::bot::irisreply::ReplyTransport;
use crate::bot::service::reply::Replies;
use crate::bot::types::{MessageContext, ReplyMetric, ReplyPolicy};
use crate::platform::plaintext::render_math_markdown;

const USAGE_KEY: &str = "bot.convert.usage";

pub async fn convert_tip<T: ReplyTransport>(replies: &Replies<T>, meta: &MessageContext) -> bool {
    let usage = replies.message(USAGE_KEY, &[]);
    let policy = ReplyPolicy {
        on_success: Some(ReplyMetric::UsageReply),
        ..ReplyPolicy::new("send_convert_usage_message_failed")
    };
    replies
        .send_markdown_with_policy(meta, &usage, policy)
        .await
}

pub async fn convert<T: ReplyTransport>(
    replies: &Replies<T>,
    meta: &MessageContext,
    prompt: &str,
) -> bool {
    let converted = render_math_markdown(prompt);
    let policy = ReplyPolicy::new("send_convert_reply_failed");
    replies
        .send_markdown_with_policy(meta, &converted, policy)
        .await
}
