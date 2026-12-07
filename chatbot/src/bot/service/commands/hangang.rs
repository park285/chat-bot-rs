use std::future::Future;

use crate::bot::irisreply::ReplyTransport;
use crate::bot::service::reply::Replies;
use crate::bot::types::{MessageContext, PolicyReplier, ReplyPolicy};
use crate::integrations::hangang::{ReportError, Reporter};

const ERROR_KEY: &str = "bot.hangang.error";

pub trait HangangReport: Sync {
    type Error: std::error::Error + Send + 'static;

    fn report(&self) -> impl Future<Output = Result<String, Self::Error>> + Send;
}

impl HangangReport for Reporter {
    type Error = ReportError;

    async fn report(&self) -> Result<String, ReportError> {
        Self::report(self).await
    }
}

pub async fn hangang<T, H>(
    replies: &Replies<T>,
    reporter: Option<&H>,
    meta: &MessageContext,
) -> bool
where
    T: ReplyTransport + Send + Sync,
    H: HangangReport,
{
    let Some(reporter) = reporter else {
        tracing::warn!(error = "hangang reporter is not configured", room = %meta.room_id, "hangang_report_failed");
        return replies
            .send_message(meta, ERROR_KEY, "send_hangang_error_message_failed")
            .await;
    };
    match reporter.report().await {
        Ok(report) => {
            let policy = ReplyPolicy::new("send_hangang_reply_failed");
            replies.send_reply_with_policy(meta, &report, policy).await
        }
        Err(error) => {
            tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "hangang_report_failed");
            replies
                .send_message(meta, ERROR_KEY, "send_hangang_error_message_failed")
                .await
        }
    }
}
