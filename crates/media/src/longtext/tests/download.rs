use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use reqwest::redirect::Policy;

use crate::longtext::download::{attachment_url, fetch_verified_text};
use crate::longtext::payload::Attachment;
use crate::longtext::{LongTextError, MAX_BYTES};
use crate::tests::support::{Reply, serve, serve_recording};
use crate::{ImageDownloader, VerifiedUrl};

const LONG_TEXT_MIME: &str = "longtext/plain";
const CONTENT_ERROR: &str = "long text content invalid or incomplete";

struct ResponseCase {
    name: &'static str,
    status: &'static str,
    mime: &'static str,
    body: Vec<u8>,
    want: &'static str,
}

const fn case(
    name: &'static str,
    status: &'static str,
    mime: &'static str,
    body: Vec<u8>,
) -> impl FnOnce(&'static str) -> ResponseCase {
    move |want| ResponseCase {
        name,
        status,
        mime,
        body,
        want,
    }
}
const PREVIEW: &str = "!질문 preview";

fn attachment(path: &str, size: i64) -> Attachment {
    Attachment {
        sliced: true,
        path: path.to_owned(),
        size,
    }
}

async fn fetch(reply: Reply, size: i64) -> Result<String, LongTextError> {
    let base = serve(reply).await;
    let client = ImageDownloader::test_client(Policy::none()).expect("client");
    let metadata = attachment("/private/capability.txt", size);
    fetch_verified_text(
        &client,
        VerifiedUrl::unverified(&format!("{base}/private/capability.txt")),
        &metadata,
        PREVIEW,
    )
    .await
}

fn declared_size(body: &[u8]) -> i64 {
    match i64::try_from(body.len()) {
        Ok(size) if size > 0 && body.len() <= MAX_BYTES => size,
        _ => 100,
    }
}

fn attachment_refused(path: &str, size: i64) -> bool {
    matches!(
        attachment_url(&attachment(path, size)),
        Err(LongTextError::Attachment)
    )
}

#[test]
fn attachment_urls_reject_untrusted_targets() {
    for path in [
        "https://evil.test/x.txt",
        "//evil.test/x.txt",
        "/../x.txt",
        "/x/../y.txt",
        "/%2e%2e/x.txt",
        "/x.txt?secret=1",
        "/x.txt#fragment",
        "/x\\y.txt",
        "/x.json",
        "/x.txt\n",
        "/./x.txt",
        "/x//y.txt",
        "/가.txt",
    ] {
        assert!(attachment_refused(path, 100), "{path}");
    }
    let max = i64::try_from(MAX_BYTES).expect("max");
    for size in [-1, 0, max + 1] {
        assert!(attachment_refused("/test/x.txt", size), "{size}");
    }
    let long_path = format!("/{}.txt", "a".repeat(1019));
    assert_eq!(long_path.len(), 1024);
    assert!(attachment_url(&attachment(&long_path, max)).is_ok());
    let too_long = format!("/{}.txt", "a".repeat(1020));
    assert!(attachment_refused(&too_long, max));
}

fn response_cases() -> [ResponseCase; 7] {
    let too_large = [PREVIEW.as_bytes(), "a".repeat(MAX_BYTES).as_bytes()].concat();
    [
        case(
            "missing",
            "404 Not Found",
            "text/plain",
            b"missing".to_vec(),
        )("long text download failed: download image status 404"),
        case(
            "html",
            "200 OK",
            "text/html",
            format!("{PREVIEW} tail").into_bytes(),
        )(CONTENT_ERROR),
        case(
            "wrong prefix",
            "200 OK",
            LONG_TEXT_MIME,
            b"other question".to_vec(),
        )(CONTENT_ERROR),
        case(
            "preview only",
            "200 OK",
            LONG_TEXT_MIME,
            PREVIEW.as_bytes().to_vec(),
        )(CONTENT_ERROR),
        case(
            "invalid UTF8",
            "200 OK",
            LONG_TEXT_MIME,
            [PREVIEW.as_bytes(), b"\xff"].concat(),
        )(CONTENT_ERROR),
        case(
            "NUL",
            "200 OK",
            LONG_TEXT_MIME,
            [PREVIEW.as_bytes(), b"\0tail"].concat(),
        )(CONTENT_ERROR),
        case("too large", "200 OK", LONG_TEXT_MIME, too_large)(
            "long text download failed: image exceeds 262144 bytes",
        ),
    ]
}

#[tokio::test]
async fn invalid_or_incomplete_responses_are_classified_without_leaking_the_path() {
    for case in response_cases() {
        let reply = Reply {
            status: case.status,
            ..Reply::ok(case.mime, &case.body)
        };
        let error = fetch(reply, declared_size(&case.body))
            .await
            .expect_err(case.name);
        assert_eq!(Chain(&error).to_string(), case.want, "{}", case.name);
    }
}

#[tokio::test]
async fn interrupted_downloads_keep_their_cause_without_the_path() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind responder");
    let address = listener.local_addr().expect("responder address");
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    let client = ImageDownloader::test_client(Policy::none()).expect("client");
    let endpoint = format!("http://{address}/private/capability.txt");
    let metadata = attachment("/private/capability.txt", 100);
    let error = fetch_verified_text(
        &client,
        VerifiedUrl::unverified(&endpoint),
        &metadata,
        PREVIEW,
    )
    .await
    .expect_err("interrupted download");
    let shown = Chain(&error).to_string();
    assert!(
        shown.starts_with("long text download failed: download image: "),
        "{shown}"
    );
    assert!(!shown.contains("capability"), "{shown}");
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let full = format!("{PREVIEW} tail");
    let target = serve(Reply::ok(LONG_TEXT_MIME, full.as_bytes())).await;
    let reply = Reply {
        status: "302 Found",
        headers: vec![("Location", format!("{target}/private/capability.txt"))],
        body: Vec::new(),
        delay: Duration::ZERO,
    };
    let error = fetch(reply, declared_size(full.as_bytes()))
        .await
        .expect_err("redirect");
    assert_eq!(
        Chain(&error).to_string(),
        "long text download failed: download image status 302"
    );
}

#[tokio::test]
async fn declared_size_must_match_the_body() {
    let body = "preview with full text";
    let base = serve(Reply::ok(LONG_TEXT_MIME, body.as_bytes())).await;
    let client = ImageDownloader::test_client(Policy::none()).expect("client");
    let size = i64::try_from(body.len()).expect("size");
    for (declared, want) in [(size + 1, None), (size, Some(body))] {
        let metadata = attachment("/test/long.txt", declared);
        let result = fetch_verified_text(
            &client,
            VerifiedUrl::unverified(&format!("{base}/test/long.txt")),
            &metadata,
            "preview",
        )
        .await;
        let text = match result {
            Ok(text) => Some(text),
            Err(LongTextError::Content) => None,
            Err(error) => panic!("{declared}: {error}"),
        };
        assert_eq!(text.as_deref(), want, "{declared}");
    }
}

#[tokio::test]
async fn full_text_is_returned_for_parameterized_long_text() {
    let full = format!("{PREVIEW}{}마지막 질문", " 나머지 수식과 조건".repeat(4000));
    let reply = Reply::ok("longtext/plain; charset=utf-8", full.as_bytes());
    let (base, heads) = serve_recording(reply).await;
    let client = ImageDownloader::test_client(Policy::none()).expect("client");
    let metadata = attachment("/private/capability.txt", declared_size(full.as_bytes()));
    let got = fetch_verified_text(
        &client,
        VerifiedUrl::unverified(&format!("{base}/private/capability.txt")),
        &metadata,
        PREVIEW,
    )
    .await;
    assert_eq!(got.expect("full text"), full);
    let heads = heads.lock().expect("request heads").clone();
    let [head] = heads.as_slice() else {
        panic!("expected one download request, got {heads:?}");
    };
    assert!(
        head.starts_with("GET /private/capability.txt HTTP/1.1\r\n"),
        "{head}"
    );
    let lowered = head.to_ascii_lowercase();
    assert!(!lowered.contains("\r\nauthorization:"), "{head}");
    assert!(!lowered.contains("\r\ncookie:"), "{head}");
}
