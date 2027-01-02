use std::time::Duration;

pub const MEDIA_REF_VERSION: i64 = 1;

pub const MAX_CHUNK_BYTES: usize = 512 * 1024;

pub const MAX_FILE_BYTES: usize = 30 * 1024 * 1024;

pub const MAX_MEDIA_COUNT: usize = 10;

pub const BROKER_TIMEOUT: Duration = Duration::from_secs(30);

pub const INLINE_MEDIA_WORK_BYTES: usize = 64 << 10;
