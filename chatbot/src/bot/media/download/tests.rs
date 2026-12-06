use std::net::{IpAddr, SocketAddr};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::dns::filter_public_addrs;
use super::{
    DownloadError, DownloadLimit, UrlError, download_with_client, image_content_type,
    image_http_client, is_public_ip, test_image_http_client, validate_image_download_url,
};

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
    let client = test_image_http_client().expect("client");
    let url = format!("http://{address}/private-album/img.jpg?page=2");
    let error = download_with_client(&client, &url, DownloadLimit::DEFAULT, image_content_type)
        .await
        .expect_err("closed port");
    assert!(matches!(error, DownloadError::Request(_)), "{error:?}");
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
    let client = test_image_http_client().expect("client");
    let url = format!("http://{address}/private-album/img.jpg?page=2");
    let error = download_with_client(&client, &url, DownloadLimit::DEFAULT, image_content_type)
        .await
        .expect_err("truncated body");
    server.await.expect("server");
    assert!(matches!(error, DownloadError::Body(_)), "{error:?}");
    let shown = format!("{error} {error:?}");
    assert!(
        !shown.contains("private-album") && !shown.contains("page=2"),
        "{shown}"
    );
}

#[test]
fn public_ip_guard_rejects_non_public_and_mapped_addresses() {
    for addr in [
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.254",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fc00::1",
        "fd12:3456:789a::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:100.64.0.1",
    ] {
        let ip: IpAddr = addr.parse().expect("ip");
        assert!(!is_public_ip(ip), "{addr} should be rejected");
    }

    for addr in [
        "1.1.1.1",
        "8.8.8.8",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        let ip: IpAddr = addr.parse().expect("ip");
        assert!(is_public_ip(ip), "{addr} should be allowed");
    }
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
    let error = download_with_client(
        &client,
        "http://127.0.0.1:9/img.jpg",
        DownloadLimit::DEFAULT,
        image_content_type,
    )
    .await
    .expect_err("plain http refused");
    assert!(matches!(error, DownloadError::Request(_)), "{error:?}");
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
    let client = test_image_http_client().expect("client");
    let url = format!("http://{address}/img.png");
    let error = download_with_client(&client, &url, DownloadLimit::new(10), image_content_type)
        .await
        .expect_err("oversized content-length");
    server.abort();
    assert!(
        matches!(error, DownloadError::TooLarge { limit: 10 }),
        "{error:?}"
    );
}
