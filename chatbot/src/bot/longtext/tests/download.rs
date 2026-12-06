use std::time::Duration;

use reqwest::redirect::Policy;

use crate::bot::longtext::download::{attachment_url, fetch_text};
use crate::bot::longtext::payload::Attachment;
use crate::bot::longtext::{LongTextError, MAX_BYTES};
use crate::bot::media::test_http_client;
use crate::bot::media::tests::support::{Reply, serve, serve_recording};

const LONG_TEXT_MIME: &str = "longtext/plain";

struct ResponseCase {
    name: &'static str,
    status: &'static str,
    mime: &'static str,
    body: Vec<u8>,
    want: LongTextError,
}

const fn case(
    name: &'static str,
    status: &'static str,
    mime: &'static str,
    body: Vec<u8>,
) -> impl FnOnce(LongTextError) -> ResponseCase {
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
    let client = test_http_client(Policy::none()).expect("client");
    let metadata = attachment("/private/capability.txt", size);
    fetch_text(
        &client,
        &format!("{base}/private/capability.txt"),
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
        assert_eq!(
            attachment_url(&attachment(path, 100)),
            Err(LongTextError::Attachment),
            "{path}"
        );
    }
    let max = i64::try_from(MAX_BYTES).expect("max");
    for size in [-1, 0, max + 1] {
        assert_eq!(
            attachment_url(&attachment("/test/x.txt", size)),
            Err(LongTextError::Attachment)
        );
    }
    let long_path = format!("/{}.txt", "a".repeat(1019));
    assert_eq!(long_path.len(), 1024);
    assert!(attachment_url(&attachment(&long_path, max)).is_ok());
    let too_long = format!("/{}.txt", "a".repeat(1020));
    assert_eq!(
        attachment_url(&attachment(&too_long, max)),
        Err(LongTextError::Attachment)
    );
}

fn response_cases() -> [ResponseCase; 7] {
    let too_large = [PREVIEW.as_bytes(), "a".repeat(MAX_BYTES).as_bytes()].concat();
    [
        case(
            "missing",
            "404 Not Found",
            "text/plain",
            b"missing".to_vec(),
        )(LongTextError::Download),
        case(
            "html",
            "200 OK",
            "text/html",
            format!("{PREVIEW} tail").into_bytes(),
        )(LongTextError::Content),
        case(
            "wrong prefix",
            "200 OK",
            LONG_TEXT_MIME,
            b"other question".to_vec(),
        )(LongTextError::Content),
        case(
            "preview only",
            "200 OK",
            LONG_TEXT_MIME,
            PREVIEW.as_bytes().to_vec(),
        )(LongTextError::Content),
        case(
            "invalid UTF8",
            "200 OK",
            LONG_TEXT_MIME,
            [PREVIEW.as_bytes(), b"\xff"].concat(),
        )(LongTextError::Content),
        case(
            "NUL",
            "200 OK",
            LONG_TEXT_MIME,
            [PREVIEW.as_bytes(), b"\0tail"].concat(),
        )(LongTextError::Content),
        case("too large", "200 OK", LONG_TEXT_MIME, too_large)(LongTextError::Download),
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
        assert_eq!(error, case.want, "{}", case.name);
        assert!(!error.to_string().contains("capability"), "{}", case.name);
    }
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
    assert_eq!(
        fetch(reply, declared_size(full.as_bytes())).await,
        Err(LongTextError::Download)
    );
}

#[tokio::test]
async fn declared_size_must_match_the_body() {
    let body = "preview with full text";
    let base = serve(Reply::ok(LONG_TEXT_MIME, body.as_bytes())).await;
    let client = test_http_client(Policy::none()).expect("client");
    let size = i64::try_from(body.len()).expect("size");
    for (declared, want) in [
        (size + 1, Err(LongTextError::Content)),
        (size, Ok(body.to_owned())),
    ] {
        let metadata = attachment("/test/long.txt", declared);
        let result = fetch_text(
            &client,
            &format!("{base}/test/long.txt"),
            &metadata,
            "preview",
        )
        .await;
        assert_eq!(result, want);
    }
}

#[tokio::test]
async fn full_text_is_returned_for_parameterized_long_text() {
    let full = format!("{PREVIEW}{}마지막 질문", " 나머지 수식과 조건".repeat(4000));
    let reply = Reply::ok("longtext/plain; charset=utf-8", full.as_bytes());
    let (base, heads) = serve_recording(reply).await;
    let client = test_http_client(Policy::none()).expect("client");
    let metadata = attachment("/private/capability.txt", declared_size(full.as_bytes()));
    let got = fetch_text(
        &client,
        &format!("{base}/private/capability.txt"),
        &metadata,
        PREVIEW,
    )
    .await;
    assert_eq!(got, Ok(full));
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
