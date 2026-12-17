use iris_client::webhook::{MESSAGE_TYPE_FILE, MESSAGE_TYPE_MULTI_PHOTO, MESSAGE_TYPE_PHOTO};

use crate::media::{
    CapabilityIdentity, ImageSource, InvalidMediaMarker, MediaKind, attachment_declares,
    parse_direct_sources, parse_referenced_sources,
};

const INVALID: InvalidMediaMarker = InvalidMediaMarker { declared: true };

fn identity() -> CapabilityIdentity {
    CapabilityIdentity {
        message_id: "outer-message".to_owned(),
        source_generation_id: Some(3),
        raw_source_log_id: Some(101),
        source_log_id: Some(202),
        chat_id: "303".to_owned(),
        chat_log_id: "404".to_owned(),
    }
}

fn refs(sources: &[ImageSource]) -> Vec<(usize, usize, MediaKind)> {
    sources
        .iter()
        .filter_map(ImageSource::media_ref)
        .map(|media_ref| {
            (
                media_ref.media_index(),
                media_ref.media_count(),
                media_ref.kind(),
            )
        })
        .collect()
}

#[test]
fn direct_markers_bind_to_the_outer_identity() {
    let identity = CapabilityIdentity {
        message_id: "outer-message-id".to_owned(),
        source_generation_id: Some(0),
        raw_source_log_id: Some(41),
        source_log_id: Some(73),
        chat_id: "9223372036854775806".to_owned(),
        chat_log_id: "9223372036854775805".to_owned(),
    };
    let sources = parse_direct_sources(
        MESSAGE_TYPE_MULTI_PHOTO,
        r#"{"width":1,"media":{"version":1,"type":"27","count":2,"items":[{"index":0},{"index":1}]}}"#,
        &identity,
    )
    .expect("valid marker")
    .expect("declared marker");
    assert_eq!(
        refs(&sources),
        [(0, 2, MediaKind::MultiPhoto), (1, 2, MediaKind::MultiPhoto)]
    );
    for source in &sources {
        let media_ref = source.media_ref().expect("capability");
        assert_eq!(
            (
                media_ref.message_id(),
                media_ref.source_generation_id(),
                media_ref.raw_source_log_id()
            ),
            ("outer-message-id", 0, 41)
        );
        assert_eq!(
            (
                media_ref.source_log_id(),
                media_ref.chat_id(),
                media_ref.chat_log_id()
            ),
            (73, "9223372036854775806", "9223372036854775805")
        );
    }
}

#[test]
fn referenced_selectors_stay_out_of_the_authorization_identity() {
    let sources = parse_referenced_sources(
        r#"{"src_type":"2","srcLogId":"900","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        &identity(),
    )
    .expect("valid marker")
    .expect("declared marker");
    let media_ref = sources[0].media_ref().expect("capability");
    assert_eq!(
        (
            media_ref.message_id(),
            media_ref.raw_source_log_id(),
            media_ref.source_log_id()
        ),
        ("outer-message", 101, 202)
    );
    let encoded = serde_json::to_string(media_ref).expect("encode");
    assert!(!encoded.contains(r#""900""#), "{encoded}");
}

#[test]
fn type_eighteen_markers_describe_files() {
    let sources = parse_direct_sources(
        MESSAGE_TYPE_FILE,
        r#"{"media":{"version":1,"type":"18","count":1,"items":[{"index":0}]}}"#,
        &identity(),
    )
    .expect("valid marker")
    .expect("declared marker");
    assert_eq!(refs(&sources), [(0, 1, MediaKind::File)]);
}

#[test]
fn non_canonical_or_ambiguous_direct_markers_are_declared_invalid() {
    for attachment in [
        r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0,"url":"x"}]}}"#,
        r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}],"token":"x"}}"#,
        r#"{"media":{"version":1,"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]},"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"media":{"version":1,"type":"27","count":2,"items":[{"index":0},{"index":0}]}}"#,
        r#"{"media":{"version":1,"type":"27","count":2,"items":[{"index":0},{"index":2}]}}"#,
        r#"{"media":{"version":1,"type":"27","count":2,"items":[{"index":1},{"index":0}]}}"#,
        r#"{"srcLogId":"selector","media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"media":{"version":1,"type":"18","count":1,"items":[{"index":0}]}}"#,
    ] {
        assert_eq!(
            parse_direct_sources(MESSAGE_TYPE_PHOTO, attachment, &identity()),
            Err(INVALID),
            "{attachment}"
        );
    }
}

#[test]
fn non_canonical_referenced_markers_are_declared_invalid() {
    for attachment in [
        r#"{"src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"2","srcLogId":" ","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"2","srcLogId":"not-numeric","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"2","srcLogId":"01","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"27","srcLogId":"900","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"srcLogId":"900","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"2","src_logId":"900","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        r#"{"src_type":"2","srcLogId":"900","media":{"version":1,"type":"2","count":1,"items":[{"index":0}]},"src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
    ] {
        assert_eq!(
            parse_referenced_sources(attachment, &identity()),
            Err(INVALID),
            "{attachment}"
        );
    }
}

#[test]
fn outer_identity_must_be_complete() {
    let identity = CapabilityIdentity {
        source_generation_id: None,
        ..identity()
    };
    let result = parse_direct_sources(
        MESSAGE_TYPE_PHOTO,
        r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
        &identity,
    );
    assert_eq!(result, Err(INVALID));
}

#[test]
fn malformed_attachments_report_whether_the_key_was_reached() {
    let cases = [
        ("", Ok(None)),
        (r#"{"width":1}"#, Ok(None)),
        (r#"{"media":"#, Err(InvalidMediaMarker { declared: true })),
        (
            r#"{"width":1,"width":2,"media":{}}"#,
            Err(InvalidMediaMarker { declared: false }),
        ),
        (
            r#"{"\u006dedia":{"x":1,"x":2}}"#,
            Err(InvalidMediaMarker { declared: true }),
        ),
        (
            r#"{"a":{"b":1,"b":2}} "#,
            Err(InvalidMediaMarker { declared: false }),
        ),
        ("[1]", Err(InvalidMediaMarker { declared: false })),
    ];
    for (attachment, want) in cases {
        assert_eq!(
            parse_direct_sources(MESSAGE_TYPE_PHOTO, attachment, &identity()),
            want,
            "{attachment}"
        );
    }
    assert!(attachment_declares(r#" {"src_media" "#, "src_media"));
    assert!(!attachment_declares(
        r#"{"a":[1,}, "src_media":1}"#,
        "src_media"
    ));
}
