use std::assert_matches;
use std::time::Duration;

use chatbot_platform::useragent::KAKAOTALK_ANDROID;
use reqwest::Client;

use super::support::{Reply, serve, serve_recording};
use crate::{
    ContentTypeError, DownloadError, DownloadLimit, ImageDownloader, MAX_IMAGE_BYTES, UrlError,
    VerifiedUrl, download_verified_with_client, image_content_type, validate_image_download_url,
};

fn plain_client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client")
}

#[test]
fn image_urls_must_be_https_on_kakao_hosts() {
    let host_denied = |host: &str| Err(UrlError::HostDenied(host.to_owned()));
    let cases = [
        ("https://dn-m.talk.kakao.com/img.jpg", Ok(())),
        ("https://dn.talk.kakao.com/path/photo.png", Ok(())),
        ("https://mud-kage.kakao.com/thumb.jpg", Ok(())),
        (
            "http://dn-m.talk.kakao.com/img.jpg",
            Err(UrlError::NotHttps),
        ),
        ("ftp://dn-m.talk.kakao.com/img.jpg", Err(UrlError::NotHttps)),
        ("//dn-m.talk.kakao.com/img.jpg", Err(UrlError::NotHttps)),
        (
            "https://talk.kakaocdn.net/dna/path/img.jpg?credential=abc",
            Ok(()),
        ),
        ("https://sub.dn-m.talk.kakao.com/img.jpg", Ok(())),
        (
            "https://evil.example.com/img.jpg",
            host_denied("evil.example.com"),
        ),
        ("https://127.0.0.1/secret", host_denied("127.0.0.1")),
        (
            "https://evil-kakao.com/img.jpg",
            host_denied("evil-kakao.com"),
        ),
        ("https://DN.KAKAO.COM/img.jpg", Ok(())),
        ("https://Dn.Kakao.com/img.jpg", Ok(())),
        ("https://dn.kakao.com\n/img.jpg", Err(UrlError::Invalid)),
    ];
    for (raw, want) in cases {
        assert_eq!(validate_image_download_url(raw).map(drop), want, "{raw}");
    }
}

#[test]
fn byte_limits_only_tighten_the_image_ceiling() {
    assert_eq!(DownloadLimit::new(0).bytes(), MAX_IMAGE_BYTES);
    assert_eq!(DownloadLimit::new(MAX_IMAGE_BYTES).bytes(), MAX_IMAGE_BYTES);
    assert_eq!(DownloadLimit::new(5).bytes(), 5);
    assert_eq!(DownloadLimit::default(), DownloadLimit::DEFAULT);
}

#[tokio::test]
async fn image_downloads_reject_insecure_and_foreign_urls_before_fetching() {
    let downloader = ImageDownloader::new().expect("downloader");
    let insecure = downloader
        .download_image("http://dn-m.talk.kakao.com/img.jpg", DownloadLimit::DEFAULT)
        .await;
    assert_matches!(insecure, Err(DownloadError::Url(UrlError::NotHttps)));
    let foreign = downloader
        .download_image("https://evil.example.com/img.jpg", DownloadLimit::DEFAULT)
        .await;
    assert_matches!(foreign, Err(DownloadError::Url(UrlError::HostDenied(_))));
}

#[tokio::test]
async fn redirects_are_refused_by_the_image_client() {
    let base = serve(Reply {
        status: "302 Found",
        headers: vec![("Location", "https://evil.example.com/stolen".to_owned())],
        body: Vec::new(),
        delay: Duration::ZERO,
    })
    .await;
    let client = ImageDownloader::redirect_refusing_test_client().expect("image client");
    let result = download_verified_with_client(
        &client,
        VerifiedUrl::unverified(&format!("{base}/img.jpg")),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await;
    assert_matches!(result, Err(DownloadError::Redirect), "{result:?}");
}

#[tokio::test]
async fn non_image_content_types_are_rejected() {
    for (content_type, body) in [
        ("text/html", &b"<html>phishing</html>"[..]),
        ("application/octet-stream", &[0xff, 0xd8, 0xff][..]),
    ] {
        let base = serve(Reply::ok(content_type, body)).await;
        let result = download_verified_with_client(
            &plain_client(),
            VerifiedUrl::unverified(&format!("{base}/x")),
            DownloadLimit::DEFAULT,
            image_content_type,
        )
        .await;
        assert_matches!(
            &result,
            Err(DownloadError::ContentType(ContentTypeError(raw))) if raw == content_type,
            "{result:?}",
        );
    }
}

#[tokio::test]
async fn image_content_types_are_returned_verbatim() {
    let base = serve(Reply::ok("image/png", b"fake-png-data")).await;
    let result = download_verified_with_client(
        &plain_client(),
        VerifiedUrl::unverified(&format!("{base}/img.png")),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect("download");
    assert_eq!(
        (result.mime_type.as_str(), &result.data[..]),
        ("image/png", &b"fake-png-data"[..])
    );
}

#[tokio::test]
async fn image_downloads_send_the_kakaotalk_in_app_user_agent() {
    let (base, heads) = serve_recording(Reply::ok("image/png", b"fake-png-data")).await;
    download_verified_with_client(
        &ImageDownloader::redirect_refusing_test_client().expect("client"),
        VerifiedUrl::unverified(&format!("{base}/img.png")),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect("download");
    let head = heads
        .lock()
        .expect("request heads")
        .concat()
        .to_ascii_lowercase();
    let expected = format!(
        "\r\nuser-agent: {}\r\n",
        KAKAOTALK_ANDROID.to_ascii_lowercase()
    );
    assert!(head.contains(&expected), "{head}");
    assert!(expected.contains(" kakaotalk/"), "{expected}");
}

#[tokio::test]
async fn byte_limits_cap_the_body() {
    let base = serve(Reply::ok("image/png", b"123456")).await;
    let result = download_verified_with_client(
        &plain_client(),
        VerifiedUrl::unverified(&format!("{base}/img.png")),
        DownloadLimit::new(5),
        image_content_type,
    )
    .await;
    let error = result.expect_err("too large");
    assert_eq!(error.to_string(), "image exceeds 5 bytes");
    let exact = download_verified_with_client(
        &plain_client(),
        VerifiedUrl::unverified(&format!("{base}/img.png")),
        DownloadLimit::new(6),
        image_content_type,
    )
    .await;
    assert_eq!(exact.expect("exact limit").data, &b"123456"[..]);
}

#[tokio::test]
async fn non_ok_statuses_are_reported() {
    let base = serve(Reply {
        status: "404 Not Found",
        ..Reply::ok("image/png", b"missing")
    })
    .await;
    let result = download_verified_with_client(
        &plain_client(),
        VerifiedUrl::unverified(&format!("{base}/img.png")),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await;
    assert_matches!(result, Err(DownloadError::Status(404)), "{result:?}");
}

#[tokio::test]
async fn slow_servers_hit_the_client_timeout() {
    let base = serve(Reply {
        delay: Duration::from_secs(2),
        ..Reply::ok("image/png", b"late")
    })
    .await;
    let client = Client::builder()
        .timeout(Duration::from_millis(50))
        .build()
        .expect("client");
    let result = download_verified_with_client(
        &client,
        VerifiedUrl::unverified(&format!("{base}/slow.jpg")),
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await;
    let error = result.expect_err("timeout");
    assert!(error.is_timeout(), "{error:?}");
}
