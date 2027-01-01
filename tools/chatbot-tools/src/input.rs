use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub fn read_bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    read_bounded(File::open(path)?, limit)
}

pub fn read_bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)?;
    if u64::try_from(data.len()).unwrap_or(u64::MAX) > limit {
        return Err(io::Error::other(format!("input exceeds {limit} bytes")));
    }
    Ok(data)
}
