mod client;
mod comment;
mod error;
mod report;

#[cfg(test)]
mod tests;

pub use client::Client;
pub use comment::CommentPicker;
pub use error::{ClientError, CommentsError, FetchError, ReportError};
pub use report::{Report, StationTemp};

#[derive(Debug, Clone)]
pub struct Reporter {
    client: Client,
    comments: Option<CommentPicker>,
}

impl Reporter {
    pub const fn new(client: Client, comments: Option<CommentPicker>) -> Self {
        Self { client, comments }
    }

    pub async fn report(&self) -> Result<String, ReportError> {
        let report = self.client.fetch().await.map_err(ReportError)?;
        let comment = self
            .comments
            .as_ref()
            .and_then(|comments| comments.pick(report.average_temp()));
        Ok(report.format(comment))
    }
}
