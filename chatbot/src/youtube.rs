#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

use regex::Regex;
use thiserror::Error;
use url::{Url, form_urlencoded};

use crate::platform::weburl::{self, Authority};

pub const MAX_VIDEOS: usize = 10;

const WATCH_URL: &str = "https://www.youtube.com/watch?v=";
const VIDEO_ID_LEN: usize = 11;
const MAX_QUERY_PARAMS: usize = 10_000;
const KNOWN_HOSTS: [&str; 8] = [
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtu.be",
    "www.youtu.be",
    "youtube-nocookie.com",
    "www.youtube-nocookie.com",
];
const SHORT_LINK_HOSTS: [&str; 2] = ["youtu.be", "www.youtu.be"];
const VIDEO_PATH_KINDS: [&str; 3] = ["shorts", "embed", "live"];
const TRAILING_PUNCTUATION: [char; 6] = ['.', ',', ';', ':', '!', '?'];

static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)https?://[^\t\n\f\r <>"'()\[\]{}]+"#).expect("YouTube URL pattern compiles")
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum Error {
    #[error("not a supported YouTube video URL")]
    NotVideo,
    #[error("invalid YouTube video URL")]
    InvalidVideoUrl,
    #[error("at most ten YouTube videos can be attached to one request")]
    TooManyVideos,
}

pub fn extract(text: &str) -> Result<Vec<String>, Error> {
    let mut videos = Vec::new();
    for found in URL_PATTERN.find_iter(text) {
        let canonical = match canonical_url(found.as_str().trim_end_matches(TRAILING_PUNCTUATION)) {
            Ok(canonical) => canonical,
            Err(Error::NotVideo) => continue,
            Err(error) => return Err(error),
        };
        if videos.contains(&canonical) {
            continue;
        }
        if videos.len() == MAX_VIDEOS {
            return Err(Error::TooManyVideos);
        }
        videos.push(canonical);
    }
    Ok(videos)
}

pub fn canonical_url(raw: &str) -> Result<String, Error> {
    let Some(url) = parse(raw) else {
        return Err(if recognized_authority(raw) {
            Error::InvalidVideoUrl
        } else {
            Error::NotVideo
        });
    };
    let typed = Authority::of(raw).ok_or(Error::NotVideo)?;
    let host = known_host(typed.host)
        .or_else(|| url.host_str().and_then(known_host))
        .ok_or(Error::NotVideo)?;
    if !matches!(url.scheme(), "http" | "https") || typed.userinfo.is_some() || typed.has_port() {
        return Err(Error::InvalidVideoUrl);
    }
    let id = video_id(host, &url)?;
    if valid_video_id(&id) {
        Ok(format!("{WATCH_URL}{id}"))
    } else {
        Err(Error::InvalidVideoUrl)
    }
}

fn parse(raw: &str) -> Option<Url> {
    let reference = raw.split_once('#').map_or(raw, |(reference, _)| reference);
    if weburl::repairable(reference) {
        None
    } else {
        Url::parse(raw).ok().filter(weburl::components_decodable)
    }
}

fn recognized_authority(raw: &str) -> bool {
    if let Some(recognized) = raw.strip_prefix("//").and_then(relative_authority) {
        return recognized;
    }
    let Some((_, rest)) = raw.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    known_host(host).is_some()
}

fn relative_authority(rest: &str) -> Option<bool> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let ip_literal = authority
        .strip_prefix('[')
        .and_then(|inner| inner.split_once(']'))
        .and_then(|(literal, _)| literal.split('%').next())
        .is_some_and(|address| address.parse::<Ipv6Addr>().is_ok());
    if ip_literal {
        return Some(false);
    }
    Url::parse(&format!("https://{rest}"))
        .ok()
        .map(|url| url.host_str().and_then(known_host).is_some())
}

fn known_host(host: &str) -> Option<&'static str> {
    let lowered = ascii_lowercase(host)?;
    KNOWN_HOSTS.into_iter().find(|known| *known == lowered)
}

fn ascii_lowercase(raw: &str) -> Option<String> {
    raw.chars()
        .map(|letter| match letter {
            '\u{130}' => Some('i'),
            '\u{212a}' => Some('k'),
            ascii if ascii.is_ascii() => Some(ascii.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

fn video_id(host: &str, url: &Url) -> Result<String, Error> {
    let decoded = weburl::percent_decode(url.path()).ok_or(Error::InvalidVideoUrl)?;
    let full = String::from_utf8_lossy(&decoded);
    let path = full.strip_suffix('/').unwrap_or(&full);
    let relative = path.strip_prefix('/').unwrap_or(path);
    if SHORT_LINK_HOSTS.contains(&host) {
        return Ok(relative.to_owned());
    }
    if path == "/watch" {
        let mut ids = query_values(url.query().unwrap_or_default(), "v").take(2);
        return match (ids.next(), ids.next()) {
            (Some(id), None) => Ok(id.into_owned()),
            _ => Err(Error::InvalidVideoUrl),
        };
    }
    let (kind, id) = relative.split_once('/').ok_or(Error::NotVideo)?;
    if VIDEO_PATH_KINDS.contains(&kind) {
        Ok(id.to_owned())
    } else {
        Err(Error::NotVideo)
    }
}

fn query_values<'a>(query: &'a str, name: &'a str) -> impl Iterator<Item = Cow<'a, str>> {
    let query = if query.matches('&').count() < MAX_QUERY_PARAMS {
        query
    } else {
        ""
    };
    query
        .split('&')
        .filter(|pair| !pair.contains(';') && weburl::escapes_valid(pair))
        .flat_map(|pair| form_urlencoded::parse(pair.as_bytes()))
        .filter(move |(key, _)| key == name)
        .map(|(_, value)| value)
}

fn valid_video_id(id: &str) -> bool {
    id.len() == VIDEO_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
