use tokio_util::bytes::Bytes;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageDownloadResult {
    pub data: Bytes,
    pub mime_type: String,
}
