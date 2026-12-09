use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::wire::provider::markers;
use crate::wire::record::{accepted, decode, line};

#[test]
fn reply_decode_and_line_encode_valid_payloads() {
    let valid = br#"{"clientRequestId":"m1","type":"text","room":"81","threadId":"t1","data":"hello","mentions":[{"userId":42,"at":[0],"len":3}]}"#;
    let reply = decode(valid).expect("valid reply");
    let encoded = line(&reply, &accepted(&reply)).expect("encode reply record");
    let parsed: Value = serde_json::from_str(&encoded).expect("record json");
    assert_eq!(parsed["request"]["room"], "81");
    assert_eq!(parsed["request"]["type"], "text");
    assert_eq!(parsed["request"]["data"], "hello");
    assert_eq!(parsed["request"]["threadId"], "t1");
    assert_eq!(
        parsed["request"]["mentions"],
        json!([{"userId": 42, "at": [0], "len": 3}])
    );
    assert_eq!(parsed["response"]["room"], "81");
}

#[test]
fn reply_decode_and_line_encode_plain_payload() {
    let plain = br#"{"type":"text","room":"81","data":"x"}"#;
    let reply = decode(plain).expect("plain reply");
    let encoded = line(&reply, &accepted(&reply)).expect("encode plain");
    let parsed: Value = serde_json::from_str(&encoded).expect("plain json");
    assert_eq!(parsed["request"]["room"], "81");
    assert_eq!(parsed["request"]["data"], "x");
}

#[test]
fn reply_decode_rejects_invalid_payloads() {
    for invalid in [
        &b""[..],
        b"[]",
        b"123",
        b"{\"type\":1}",
        b"{\"room\":false}",
        b"{\"clientRequestId\":\"m1\",\"type\":\"text\",\"room\":\"81\",\"data\":\"x\",\"mentions\":[{\"userId\":1e3}]}",
        b"{broken",
    ] {
        assert_eq!(
            decode(invalid),
            None,
            "{}",
            String::from_utf8_lossy(invalid)
        );
    }
}

#[test]
fn provider_markers_match_decoded_json_strings_including_escapes() {
    for (payload, expected) in [
        (&br#"{"input":"C1-SEED-71"}"#[..], (true, false)),
        (br#"{"input":"C1-SEED\u002d71"}"#, (true, false)),
        (
            br#"{"input":[{"text":"\u0043\u0031-FOLLOW-83"}]}"#,
            (false, true),
        ),
        (br#"{"input":["C1-SEED-71","C1-FOLLOW-83"]}"#, (true, true)),
        (br#"{"input":"ordinary prompt"}"#, (false, false)),
        (b"{}", (false, false)),
    ] {
        assert_eq!(markers(payload), Some(expected));
    }
}

#[test]
fn provider_markers_reject_non_object_and_broken_json() {
    for invalid in [&b""[..], b"true", b"[1]", b"{broken"] {
        assert_eq!(
            markers(invalid),
            None,
            "{}",
            String::from_utf8_lossy(invalid)
        );
    }
}

#[test]
fn webhook_smoke_message_id_validates_payload_and_override() {
    let payload = br#"{"messageId":"m-1","room":"81"}"#;
    assert_eq!(
        crate::webhook_smoke::message_id(payload, ""),
        Ok("m-1".to_owned())
    );
    assert_eq!(
        crate::webhook_smoke::message_id(payload, "m-1"),
        Ok("m-1".to_owned())
    );
    assert_eq!(
        crate::webhook_smoke::message_id(payload, "m-2"),
        Err("-message-id must match stdin JSON messageId".to_owned())
    );
    assert_eq!(
        crate::webhook_smoke::message_id(b"   ", ""),
        Err("stdin JSON body is required".to_owned())
    );
    for invalid in [
        &b"{"[..],
        b"{}",
        b"{\"messageId\":\"\"}",
        b"{\"messageId\":123}",
        b"[]",
    ] {
        assert!(
            crate::webhook_smoke::message_id(invalid, "").is_err(),
            "{}",
            String::from_utf8_lossy(invalid)
        );
    }
}

const REPLY_BODY_LIMIT: usize = 16 << 20;

fn nested(depth: usize, open: &str, close: &str) -> Vec<u8> {
    let mut body = br#"{"messageId":"m1","input":"#.to_vec();
    body.extend(open.repeat(depth).bytes());
    body.extend(close.repeat(depth).bytes());
    body.push(b'}');
    body
}

#[test]
fn deeply_nested_bodies_are_rejected_without_exhausting_the_stack() {
    let started = Instant::now();
    for body in [nested(100_000, "[", "]"), nested(100_000, r#"{"a":"#, "}")] {
        assert_eq!(decode(&body), None);
        assert_eq!(markers(&body), None);
        assert_eq!(
            crate::webhook_smoke::message_id(&body, ""),
            Err("stdin must be valid JSON with a string messageId".to_owned())
        );
    }
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_reply_at_the_body_limit_is_recorded_within_budget() {
    let prefix = br#"{"type":"text","room":"81","data":"x","mentions":["#;
    let count = (REPLY_BODY_LIMIT - prefix.len() - 2) / 3;
    let mut body = prefix.to_vec();
    body.extend("{},".repeat(count).bytes());
    body.truncate(body.len() - 1);
    body.extend(b"]}");
    assert!(body.len() <= REPLY_BODY_LIMIT);
    let started = Instant::now();
    let reply = decode(&body).expect("reply at the limit");
    let record = line(&reply, &accepted(&reply)).expect("encode record");
    assert_eq!(record.matches(r#"{"userId":0}"#).count(), count);
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "took {:?}",
        started.elapsed()
    );
}
