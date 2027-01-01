use std::time::Duration;

pub const PACK_PACKCON: &str = "packcon";

pub const DEFAULT_STAT_CHECK_INTERVAL: Duration = Duration::from_secs(2);

pub const DEFAULT_MAX_CACHE_BYTES: usize = 32 << 20;

pub const DEFAULT_MAX_CACHE_ENTRIES: usize = 512;

pub const MAX_IMAGE_BYTES: u64 = 10 << 20;

pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;

pub const MAX_MANIFEST_ITEMS: usize = 4096;

pub const MAX_MANIFEST_CATEGORIES: usize = 256;
