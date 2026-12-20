mod client;
mod comment;
mod error;
mod report;

#[cfg(test)]
mod tests;

pub use client::Client;
pub use comment::CommentPicker;
pub use error::{ClientError, CommentsError, FetchError, ReportError};
pub use report::{Report, Reporter, StationTemp};

const MAX_RESPONSE_BYTES: u64 = 2 << 20;
