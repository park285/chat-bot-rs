mod dns;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use reqwest::redirect::Policy;
use reqwest::tls::Version;
use reqwest::{Client, StatusCode, Url};
use tokio_util::bytes::Bytes;
use url::{Host, ParseError};

use super::MAX_IMAGE_BYTES;
use crate::bot::types::ImageDownloadResult;
use crate::platform::useragent::KAKAOTALK_ANDROID;
use crate::platform::weburl::{self, Authority};
use crate::platform::workerbudget::REFERENCED_IMAGE_DOWNLOAD_TIMEOUT;
pub use dns::is_public_ip;

pub const IMAGE_DOWNLOAD_TIMEOUT: Duration = REFERENCED_IMAGE_DOWNLOAD_TIMEOUT;
pub const IMAGE_DOWNLOAD_ALLOWED_SUFFIXES: [&str; 2] = [".kakao.com", ".kakaocdn.net"];
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IMAGE_MIME_PREFIX: &str = "image/";
const REDIRECT_REFUSED: &str = "image download redirect not allowed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedUrl(Url);

impl VerifiedUrl {
    pub fn parse(raw: &str) -> Result<Self, UrlError> {
        validate_image_download_url(raw).map(Self)
    }

    pub const fn as_url(&self) -> &Url {
        &self.0
    }

    pub fn into_url(self) -> Url {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadLimit(usize);

impl DownloadLimit {
    pub const DEFAULT: Self = Self(MAX_IMAGE_BYTES);

    pub const fn new(max_bytes: usize) -> Self {
        if max_bytes == 0 || max_bytes >= MAX_IMAGE_BYTES {
            Self::DEFAULT
        } else {
            Self(max_bytes)
        }
    }

    pub const fn bytes(self) -> usize {
        self.0
    }
}

impl Default for DownloadLimit {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlError {
    Invalid,
    NotHttps,
    Credentials,
    HostDenied(String),
}

impl fmt::Display for UrlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => formatter.write_str("parse image url: invalid URL"),
            Self::NotHttps => formatter.write_str("image download requires https"),
            Self::Credentials => {
                formatter.write_str("image download url must not carry credentials")
            }
            Self::HostDenied(host) => write!(formatter, "image download host not allowed: {host}"),
        }
    }
}

impl std::error::Error for UrlError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentTypeError(pub String);

impl fmt::Display for ContentTypeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "image download unexpected content type: {}",
            self.0
        )
    }
}

impl std::error::Error for ContentTypeError {}

#[derive(Debug)]
pub struct ClientError(reqwest::Error);

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "build media HTTP client: {}", self.0)
    }
}

impl std::error::Error for ClientError {}

#[derive(Debug)]
pub enum DownloadError<E> {
    Url(UrlError),
    Redirect,
    Request(reqwest::Error),
    Status(u16),
    TooLarge { limit: usize },
    Body(reqwest::Error),
    ContentType(E),
}

impl<E> DownloadError<E> {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Request(source) | Self::Body(source) if source.is_timeout())
    }
}

impl<E: fmt::Display> fmt::Display for DownloadError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => formatter.write_str("validate image url"),
            Self::Redirect => formatter.write_str(REDIRECT_REFUSED),
            Self::Request(_) => formatter.write_str("download image"),
            Self::Status(status) => write!(formatter, "download image status {status}"),
            Self::TooLarge { limit } => write!(formatter, "image exceeds {limit} bytes"),
            Self::Body(_) => formatter.write_str("read image body"),
            Self::ContentType(_) => formatter.write_str("resolve image content type"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for DownloadError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Url(source) => Some(source),
            Self::Request(source) | Self::Body(source) => Some(source),
            Self::ContentType(source) => Some(source),
            Self::Redirect | Self::Status(_) | Self::TooLarge { .. } => None,
        }
    }
}

pub fn is_allowed_image_host(host: &str) -> bool {
    IMAGE_DOWNLOAD_ALLOWED_SUFFIXES
        .iter()
        .any(|suffix| host == &suffix[1..] || host.ends_with(suffix))
}

pub fn validate_image_download_url(raw: &str) -> Result<Url, UrlError> {
    let url = parse_image_url(raw)?;
    if url.scheme() != "https" {
        return Err(UrlError::NotHttps);
    }
    let typed = Authority::of(raw);
    if typed.is_some_and(|authority| authority.userinfo.is_some()) {
        return Err(UrlError::Credentials);
    }
    let typed_host = typed.map_or("", |authority| authority.host);
    match url.host() {
        Some(Host::Domain(domain))
            if domain.eq_ignore_ascii_case(typed_host) && is_allowed_image_host(domain) =>
        {
            Ok(url)
        }
        _ => Err(UrlError::HostDenied(shown_host(typed_host))),
    }
}

fn parse_image_url(raw: &str) -> Result<Url, UrlError> {
    if weburl::repairable(raw) {
        let controls = raw.contains(|character: char| character.is_ascii_control());
        return Err(match weburl::scheme(raw) {
            Some(scheme) if !controls && !scheme.eq_ignore_ascii_case("https") => {
                UrlError::NotHttps
            }
            _ => UrlError::Invalid,
        });
    }
    match Url::parse(raw) {
        Ok(url) if weburl::components_decodable(&url) => Ok(url),
        Ok(_) => Err(UrlError::Invalid),
        Err(error) => Err(parse_failure(raw, error)),
    }
}

fn parse_failure(raw: &str, error: ParseError) -> UrlError {
    let typed = Authority::of(raw);
    match (weburl::scheme(raw), error) {
        (_, ParseError::InvalidPort)
            if typed.is_some_and(|authority| !authority.port_is_numeric()) =>
        {
            UrlError::Invalid
        }
        (None, ParseError::RelativeUrlWithoutBase) if !weburl::relative_with_colon(raw) => {
            UrlError::NotHttps
        }
        (Some(scheme), _) if !scheme.eq_ignore_ascii_case("https") => UrlError::NotHttps,
        (
            Some(_),
            ParseError::EmptyHost
            | ParseError::IdnaError
            | ParseError::InvalidIpv4Address
            | ParseError::InvalidIpv6Address
            | ParseError::InvalidDomainCharacter,
        ) => UrlError::HostDenied(shown_host(typed.map_or("", |authority| authority.host))),
        _ => UrlError::Invalid,
    }
}

fn shown_host(typed: &str) -> String {
    weburl::decoded_host(typed).unwrap_or_else(|| typed.to_owned())
}

pub fn image_content_type(raw: &str, _data: &[u8]) -> Result<String, ContentTypeError> {
    if raw.starts_with(IMAGE_MIME_PREFIX) {
        Ok(raw.to_owned())
    } else {
        Err(ContentTypeError(raw.to_owned()))
    }
}

pub fn media_http_client(redirect: Policy) -> Result<Client, ClientError> {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(IMAGE_DOWNLOAD_TIMEOUT)
        .https_only(true)
        .min_tls_version(Version::TLS_1_2)
        .dns_resolver(Arc::new(dns::PublicDnsResolver))
        .redirect(redirect)
        .user_agent(KAKAOTALK_ANDROID)
        .build()
        .map_err(ClientError)
}

#[cfg(test)]
pub fn test_http_client(redirect: Policy) -> Result<Client, ClientError> {
    Client::builder()
        .timeout(IMAGE_DOWNLOAD_TIMEOUT)
        .redirect(redirect)
        .user_agent(KAKAOTALK_ANDROID)
        .build()
        .map_err(ClientError)
}

pub fn image_http_client() -> Result<Client, ClientError> {
    media_http_client(Policy::custom(|attempt| attempt.error(REDIRECT_REFUSED)))
}

#[cfg(test)]
pub fn test_image_http_client() -> Result<Client, ClientError> {
    test_http_client(Policy::custom(|attempt| attempt.error(REDIRECT_REFUSED)))
}

#[derive(Clone, Debug)]
pub struct ImageDownloader {
    client: Client,
}

impl ImageDownloader {
    pub fn new() -> Result<Self, ClientError> {
        image_http_client().map(|client| Self { client })
    }

    pub async fn download_image(
        &self,
        url: &str,
        limit: DownloadLimit,
    ) -> Result<ImageDownloadResult, DownloadError<ContentTypeError>> {
        self.download_media(url, limit, image_content_type).await
    }

    pub async fn download_media<E>(
        &self,
        url: &str,
        limit: DownloadLimit,
        resolve: impl FnOnce(&str, &[u8]) -> Result<String, E>,
    ) -> Result<ImageDownloadResult, DownloadError<E>> {
        let url = VerifiedUrl::parse(url).map_err(DownloadError::Url)?;
        fetch(&self.client, url.into_url(), limit, resolve).await
    }
}

pub async fn download_verified_with_client<E>(
    client: &Client,
    url: VerifiedUrl,
    limit: DownloadLimit,
    resolve: impl FnOnce(&str, &[u8]) -> Result<String, E>,
) -> Result<ImageDownloadResult, DownloadError<E>> {
    fetch(client, url.into_url(), limit, resolve).await
}

#[cfg(test)]
pub async fn download_with_client<E>(
    client: &Client,
    url: &str,
    limit: DownloadLimit,
    resolve: impl FnOnce(&str, &[u8]) -> Result<String, E>,
) -> Result<ImageDownloadResult, DownloadError<E>> {
    let url = Url::parse(url).map_err(|_| DownloadError::Url(UrlError::Invalid))?;
    fetch(client, url, limit, resolve).await
}

async fn fetch<E>(
    client: &Client,
    url: Url,
    limit: DownloadLimit,
    resolve: impl FnOnce(&str, &[u8]) -> Result<String, E>,
) -> Result<ImageDownloadResult, DownloadError<E>> {
    let response = client.get(url).send().await.map_err(|error| {
        if error.is_redirect() {
            DownloadError::Redirect
        } else {
            DownloadError::Request(error.without_url())
        }
    })?;
    if response.status() != StatusCode::OK {
        return Err(DownloadError::Status(response.status().as_u16()));
    }
    let max_bytes = limit.bytes();
    if response
        .content_length()
        .is_some_and(|declared| declared > u64::try_from(max_bytes).unwrap_or(u64::MAX))
    {
        return Err(DownloadError::TooLarge { limit: max_bytes });
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .map_or_else(String::new, |value| {
            String::from_utf8_lossy(value.as_bytes()).into_owned()
        });
    let data = read_limited(response, max_bytes).await?;
    let mime_type = resolve(&content_type, &data).map_err(DownloadError::ContentType)?;
    Ok(ImageDownloadResult { data, mime_type })
}

async fn read_limited<E>(
    response: reqwest::Response,
    limit: usize,
) -> Result<Bytes, DownloadError<E>> {
    httputil::read_limited(
        http::Response::from(response).into_body(),
        u64::try_from(limit).unwrap_or(u64::MAX),
    )
    .await
    .map_err(|error| match error {
        httputil::ReadError::TooLarge { .. } => DownloadError::TooLarge { limit },
        httputil::ReadError::Body(error) => DownloadError::Body(error.without_url()),
    })
}
