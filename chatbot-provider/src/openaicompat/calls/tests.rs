use super::{decode_token_count, verdict};
use crate::ai::llm::OutputError;
use crate::ai::{StatusError, TransportError};
use crate::openaicompat::breaker::Verdict;
use crate::openaicompat::error::{Error, Malformed};
use crate::openaicompat::exchange::error_fields;

fn status(code: u16) -> Error {
    Error::Status(Box::new(StatusError::new("streaming", code)))
}

#[test]
fn breaker_verdicts_follow_the_exclusion_list() {
    let cases = [
        (Ok(()), false, Verdict::Success),
        (
            Err(Error::Output(OutputError::Empty)),
            false,
            Verdict::Excluded,
        ),
        (
            Err(Error::Output(OutputError::Refusal)),
            false,
            Verdict::Excluded,
        ),
        (Err(Error::NoImage), false, Verdict::Excluded),
        (Err(Error::Refused(None)), false, Verdict::Excluded),
        (Err(Error::OutputTooLarge), false, Verdict::Excluded),
        (Err(status(400)), true, Verdict::Excluded),
        (Err(status(400)), false, Verdict::Failure),
        (Err(status(500)), true, Verdict::Failure),
        (Err(status(429)), false, Verdict::Failure),
        (
            Err(Error::Malformed(Malformed::Event)),
            false,
            Verdict::Failure,
        ),
        (
            Err(Error::StreamFailed("error".to_owned())),
            false,
            Verdict::Failure,
        ),
        (Err(Error::StreamIncomplete), false, Verdict::Failure),
        (Err(Error::ImageStreamIncomplete), false, Verdict::Failure),
        (
            Err(Error::Transport(TransportError::new("streaming", false))),
            false,
            Verdict::Failure,
        ),
    ];
    for (result, exempt, expected) in cases {
        assert_eq!(verdict(&result, exempt), expected, "{result:?} {exempt}");
    }
}

#[test]
fn token_count_body_must_be_an_object_with_a_count() {
    let bodies: [&[u8]; 4] = [
        b"[null,7]",
        br#"["response.input_tokens",9]"#,
        br#"{"input_tokens":-1}"#,
        b"{}",
    ];
    for body in bodies {
        assert!(
            matches!(
                decode_token_count(body),
                Err(Error::Malformed(Malformed::TokenCount))
            ),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
    assert_eq!(
        decode_token_count(br#"{"object":"response.input_tokens","input_tokens":7}"#).ok(),
        Some(7)
    );
}

#[test]
fn error_metadata_requires_object_envelopes() {
    assert!(error_fields(br#"[{"code":"moderation_blocked","type":"t"}]"#).is_none());
    assert!(error_fields(br#"{"error":[{"code":"moderation_blocked"}]}"#).is_none());
    let fields =
        error_fields(br#"{"error":{"code":"moderation_blocked","type":"t"}}"#).expect("fields");
    assert_eq!(
        (fields.code.as_str(), fields.kind.as_str()),
        ("moderation_blocked", "t")
    );
}
