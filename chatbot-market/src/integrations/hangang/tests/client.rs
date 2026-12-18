use chatbot_platform::errorchain::Chain;
use chatbot_platform::useragent::KAKAOTALK_ANDROID;

use std::time::Duration;

use super::super::{Client, StationTemp};
use super::{PRIMARY, client, fetch_error, http_response, never_respond, respond_once};

fn station(name: &str, temp: f64, last_update: &str) -> StationTemp {
    StationTemp {
        name: name.to_owned(),
        temp,
        last_update: last_update.to_owned(),
    }
}

#[tokio::test]
async fn fetch_sorts_known_stations_first_and_sends_the_expected_request() {
    let responder = respond_once(
        "/hangang?lang=ko",
        http_response("200 OK", PRIMARY.as_bytes()),
    )
    .await;
    let report = client(&format!(" {} ", responder.url))
        .fetch()
        .await
        .expect("fetch");
    let request = String::from_utf8(responder.request.await.expect("join")).expect("utf8");
    assert_eq!(
        report.stations,
        [
            station("선유", 9.6, "2026-03-19 04:00:00"),
            station("노량진", 10.1, "2026-03-19 04:30:00"),
            station("안양천", 10.8, "2026-03-19 05:00:00"),
            station("미상", 8.1, "2026-03-19 03:00:00"),
        ]
    );
    let lowered = request.to_ascii_lowercase();
    assert!(
        request.starts_with("GET /hangang?lang=ko HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        lowered.contains(&format!(
            "\r\nuser-agent: {}\r\n",
            KAKAOTALK_ANDROID.to_ascii_lowercase()
        )),
        "{request}"
    );
    assert!(!lowered.contains("accept-encoding"), "{request}");
}

#[tokio::test]
async fn fetch_errors_have_stable_messages() {
    let large = vec![b' '; (2 << 20) + 1];
    assert_eq!(
        [
            fetch_error(http_response(
                "500 Internal Server Error",
                b"upstream failed"
            ))
            .await,
            fetch_error(http_response(
                "200 OK",
                br#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{}}}}"#
            ))
            .await,
            fetch_error(http_response("200 OK", br#"{"STATUS":"FAIL"}"#)).await,
            fetch_error(http_response("200 OK", b"null")).await,
            fetch_error(http_response("200 OK", &large)).await,
            fetch_error(http_response("500 Internal Server Error", &large)).await,
        ],
        [
            "fetch hangang temperature: unexpected status 500 Internal Server Error",
            "hangang api returned empty stations",
            "hangang api status \"FAIL\"",
            "hangang api status \"\"",
            "fetch hangang temperature: read response body: httputil: response body exceeds limit: max_bytes=2097152",
            "fetch hangang temperature: read response body: httputil: response body exceeds limit: max_bytes=2097152",
        ]
    );
}

#[tokio::test]
async fn decoding_follows_strict_json_rules() {
    for body in [
        "not-json",
        r#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{"선유":{"TEMP":1},"선유":{"TEMP":2}}}}}"#,
        r#"{"STATUS":"OK","x":1,"x":2,"DATAs":{"DATA":{"HANGANG":{"선유":{"TEMP":1}}}}}"#,
        r#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{"선유":{"TEMP":"1"}}}}}"#,
        r#"{"STATUS":"OK"} {}"#,
        r#"["OK"]"#,
        r#"{"STATUS":"OK","DATAs":[{"HANGANG":{"선유":{"TEMP":1}}}]}"#,
        r#"{"STATUS":"OK","DATAs":{"DATA":[{"선유":{"TEMP":1}}]}}"#,
        r#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{"선유":[1,"t"]}}}}"#,
    ] {
        let error = fetch_error(http_response("200 OK", body.as_bytes())).await;
        assert!(
            error.starts_with("fetch hangang temperature: decode response json: "),
            "{body}: {error}"
        );
    }
    let responder = respond_once(
        "/",
        http_response(
            "200 OK",
            "{\"STATUS\":\"o\u{212a}\",\"status\":\"x\",\"DATAs\":{\"DATA\":{\"HANGANG\":{\"탄천\":null,\"선유\":{\"TEMP\":null,\"LAST_UPDATE\":\"t\"}}}}}".as_bytes(),
        ),
    )
    .await;
    let report = client(&responder.url).fetch().await.expect("fetch");
    assert_eq!(
        report.stations,
        [station("선유", 0.0, "t"), station("탄천", 0.0, "")]
    );
}

#[tokio::test]
async fn client_requires_timeout_and_applies_it() {
    assert_eq!(
        Client::new("http://hangang.invalid", Duration::ZERO)
            .err()
            .map_or_default(|error| Chain(&error).to_string()),
        "hangang client timeout must be > 0"
    );
    let url = never_respond().await;
    let error = Client::new(&url, Duration::from_millis(200))
        .expect("client")
        .fetch()
        .await
        .err()
        .map_or_default(|error| Chain(&error).to_string());
    assert!(
        error.starts_with("fetch hangang temperature: execute request: "),
        "{error}"
    );
}
