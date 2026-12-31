use std::assert_matches;
use std::net::SocketAddr;

use chatbot_platform::useragent::KAKAOTALK_ANDROID;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::dns::filter_public_addrs;
use super::{
    ClientError, DownloadError, DownloadLimit, IMAGE_DOWNLOAD_TIMEOUT, ImageDownloader,
    REDIRECT_REFUSED, UrlError, VerifiedUrl, download_verified_with_client, image_content_type,
    image_http_client, validate_image_download_url,
};

impl VerifiedUrl {
    pub(crate) fn unverified(raw: &str) -> Self {
        Self(Url::parse(raw).expect("test url"))
    }
}

impl ImageDownloader {
    pub(crate) fn test_client(redirect: Policy) -> Result<Client, ClientError> {
        Client::builder()
            .timeout(IMAGE_DOWNLOAD_TIMEOUT)
            .redirect(redirect)
            .user_agent(KAKAOTALK_ANDROID)
            .build()
            .map_err(ClientError)
    }

    pub(crate) fn redirect_refusing_test_client() -> Result<Client, ClientError> {
        Self::test_client(Policy::custom(|attempt| attempt.error(REDIRECT_REFUSED)))
    }
}

fn denied(host: &str) -> UrlError {
    UrlError::HostDenied(host.to_owned())
}

#[test]
fn allowed_hosts_return_the_url_the_client_dials() {
    for (raw, host) in [
        ("https://dn.kakao.com/img.jpg", "dn.kakao.com"),
        ("https://kakao.com/img.jpg", "kakao.com"),
        (
            "https://talk.kakaocdn.net:443/dna/img.jpg?expires=1",
            "talk.kakaocdn.net",
        ),
        ("HTTPS://dn.kakao.com/a%20b.jpg#frag", "dn.kakao.com"),
    ] {
        let url = validate_image_download_url(raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
        assert_eq!(url.host_str(), Some(host), "{raw}");
    }
}

#[test]
fn hosts_are_judged_by_what_the_client_would_dial() {
    for (raw, want) in [
        ("https://0x7f000001/img.jpg", denied("0x7f000001")),
        ("https://2130706433/img.jpg", denied("2130706433")),
        ("https://127.1/img.jpg", denied("127.1")),
        (
            "https://[::ffff:127.0.0.1]/img.jpg",
            denied("::ffff:127.0.0.1"),
        ),
        (
            "https://dn.kakao.com.evil.example/img.jpg",
            denied("dn.kakao.com.evil.example"),
        ),
        (
            "https://dn.kakao.com%2eevil.example/img.jpg",
            denied("dn.kakao.com%2eevil.example"),
        ),
        ("https://dn%2ekakao.com/img.jpg", denied("dn%2ekakao.com")),
        ("https://ｄｎ.kakao.com/img.jpg", denied("ｄｎ.kakao.com")),
        ("https://xkakao.com/img.jpg", denied("xkakao.com")),
        ("https://dn.kakao.com./img.jpg", denied("dn.kakao.com.")),
        ("https://[fe80::1%25eth0]/img.jpg", denied("fe80::1%eth0")),
        ("https:/dn.kakao.com/img.jpg", denied("")),
        ("https://", denied("")),
    ] {
        assert_eq!(validate_image_download_url(raw), Err(want), "{raw}");
    }
}

#[test]
fn credentials_repairs_and_bad_escapes_are_refused() {
    for (raw, want) in [
        (
            "https://dn.kakao.com@evil.example/img.jpg",
            UrlError::Credentials,
        ),
        (
            "https://evil.example@dn.kakao.com/img.jpg",
            UrlError::Credentials,
        ),
        ("https://@dn.kakao.com/img.jpg", UrlError::Credentials),
        (
            "https://evil.example\\@dn.kakao.com/img.jpg",
            UrlError::Invalid,
        ),
        (
            "https://dn.kakao.com\t.evil.example/img.jpg",
            UrlError::Invalid,
        ),
        (" https://dn.kakao.com/img.jpg", UrlError::Invalid),
        ("https://dn.kakao.com/img%zz.jpg", UrlError::Invalid),
        ("https://dn.kakao.com/img.jpg#%zz", UrlError::Invalid),
        ("https://%zz@dn.kakao.com/img.jpg", UrlError::Invalid),
        ("https://dn.kakao.com:99999/img.jpg", UrlError::Invalid),
        ("https://dn.kakao.com:x/img.jpg", UrlError::Invalid),
        (":dn.kakao.com/img.jpg", UrlError::Invalid),
        ("http://dn.kakao.com/img.jpg", UrlError::NotHttps),
        ("http://", UrlError::NotHttps),
        ("//dn.kakao.com/img.jpg", UrlError::NotHttps),
        ("http:\\\\dn.kakao.com/img.jpg", UrlError::NotHttps),
    ] {
        assert_eq!(validate_image_download_url(raw), Err(want), "{raw:?}");
    }
}

#[tokio::test]
async fn refused_connections_do_not_echo_the_request_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let client = ImageDownloader::redirect_refusing_test_client().expect("client");
    let url = format!("http://{address}/private-album/img.jpg?page=2");
    let error = download_verified_with_client(
        &client,
        VerifiedUrl::unverified(&url),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect_err("closed port");
    assert_matches!(error, DownloadError::Request(_), "{error:?}");
    let shown = format!("{error} {error:?}");
    assert!(
        !shown.contains("private-album") && !shown.contains("page=2"),
        "{shown}"
    );
}

#[tokio::test]
async fn truncated_bodies_do_not_echo_the_request_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = [0_u8; 1024];
        let read = stream.read(&mut request).await.expect("read request");
        assert!(read > 0);
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 64\r\n\r\npartial",
            )
            .await
            .expect("write response");
    });
    let client = ImageDownloader::redirect_refusing_test_client().expect("client");
    let url = format!("http://{address}/private-album/img.jpg?page=2");
    let error = download_verified_with_client(
        &client,
        VerifiedUrl::unverified(&url),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect_err("truncated body");
    server.await.expect("server");
    assert_matches!(error, DownloadError::Body(_), "{error:?}");
    let shown = format!("{error} {error:?}");
    assert!(
        !shown.contains("private-album") && !shown.contains("page=2"),
        "{shown}"
    );
}

#[test]
fn dns_filter_fails_closed_on_empty_or_mixed_addresses() {
    assert!(filter_public_addrs(Vec::<SocketAddr>::new()).is_err());

    let mixed = vec![
        SocketAddr::from(([8, 8, 8, 8], 443)),
        SocketAddr::from(([127, 0, 0, 1], 443)),
    ];
    assert!(filter_public_addrs(mixed).is_err());

    let mapped_mixed = vec![
        "8.8.8.8:443".parse::<SocketAddr>().expect("v4"),
        "[::ffff:192.168.1.1]:443"
            .parse::<SocketAddr>()
            .expect("mapped"),
    ];
    assert!(filter_public_addrs(mapped_mixed).is_err());

    for address in ["[2001:1::1]:443", "[2001:100::1]:443"] {
        let reserved = address.parse::<SocketAddr>().expect("v6");
        assert!(filter_public_addrs([reserved]).is_err(), "{address}");
    }

    let valid = vec![
        SocketAddr::from(([1, 1, 1, 1], 443)),
        "[::ffff:8.8.8.8]:443"
            .parse::<SocketAddr>()
            .expect("mapped"),
    ];
    let filtered = filter_public_addrs(valid).expect("public addrs");
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[1], SocketAddr::from(([8, 8, 8, 8], 443)));
}

#[tokio::test]
async fn production_image_client_rejects_plain_http_loopback() {
    let client = image_http_client().expect("client");
    let error = download_verified_with_client(
        &client,
        VerifiedUrl::unverified("http://127.0.0.1:9/img.jpg"),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect_err("plain http refused");
    assert_matches!(error, DownloadError::Request(_), "{error:?}");
}

#[tokio::test]
async fn oversized_content_length_fails_before_reading_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = [0_u8; 1024];
        let _ = stream.read(&mut request).await;
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 100\r\n\r\n")
            .await;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    });
    let client = ImageDownloader::redirect_refusing_test_client().expect("client");
    let url = format!("http://{address}/img.png");
    let error = download_verified_with_client(
        &client,
        VerifiedUrl::unverified(&url),
        DownloadLimit::new(10),
        image_content_type,
    )
    .await
    .expect_err("oversized content-length");
    server.abort();
    assert_matches!(error, DownloadError::TooLarge { limit: 10 }, "{error:?}");
}
