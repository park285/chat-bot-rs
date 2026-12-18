use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use chatbot_platform::plaintext::lower;

const SNIFF_BYTES: usize = 512;
const FALLBACK_CONTENT_TYPE: &str = "image/jpeg";

type Signature = (&'static [u8], &'static str);

pub struct PackRoot {
    dir: PathBuf,
}

impl PackRoot {
    pub fn open(dir: &Path) -> io::Result<Self> {
        Ok(Self {
            dir: fs::canonicalize(dir)?,
        })
    }

    fn resolve(&self, relative: &str) -> io::Result<PathBuf> {
        let resolved = fs::canonicalize(self.dir.join(relative))?;
        self.confine(&resolved)?;
        Ok(resolved)
    }

    fn confine(&self, path: &Path) -> io::Result<()> {
        if path != self.dir && path.starts_with(&self.dir) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path escapes the pack directory",
            ))
        }
    }

    pub fn open_file(&self, relative: &str) -> io::Result<(File, Metadata)> {
        self.admit(File::open(self.resolve(relative)?)?)
    }

    pub(super) fn admit(&self, file: File) -> io::Result<(File, Metadata)> {
        self.confine(&fs::read_link(format!(
            "/proc/self/fd/{}",
            file.as_raw_fd()
        ))?)?;
        let metadata = file.metadata()?;
        Ok((file, metadata))
    }
}

pub fn read_bounded(file: File, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if u64::try_from(data.len()).unwrap_or(u64::MAX) > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file grew past its size limit",
        ));
    }
    Ok(data)
}

pub fn clean_relative(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub fn content_type(relative: &str, data: &[u8]) -> &'static str {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    let extension = name.rfind('.').map_or("", |dot| &name[dot..]);
    match lower(extension).as_str() {
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        _ => sniff(&data[..data.len().min(SNIFF_BYTES)]),
    }
}

fn sniff(data: &[u8]) -> &'static str {
    const EXACT: [Signature; 7] = [
        (b"\x00\x00\x01\x00", "image/x-icon"),
        (b"\x00\x00\x02\x00", "image/x-icon"),
        (b"BM", "image/bmp"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"\x89PNG\x0D\x0A\x1A\x0A", "image/png"),
        (b"\xFF\xD8\xFF", "image/jpeg"),
    ];
    let webp = data.len() >= 14 && data.starts_with(b"RIFF") && &data[8..14] == b"WEBPVP";
    if webp {
        return "image/webp";
    }
    EXACT
        .iter()
        .find(|(signature, _)| data.starts_with(signature))
        .map_or(FALLBACK_CONTENT_TYPE, |(_, kind)| kind)
}
