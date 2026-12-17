use chatbot_platform::digest::sha256_hex;
use iris_client::MediaChunkResponse;
use iris_client::webhook::{MESSAGE_TYPE_FILE, MESSAGE_TYPE_MULTI_PHOTO, MESSAGE_TYPE_PHOTO};

use super::support::{GIF, parts, photo_ref};
use crate::media::{
    ImageSource, InvalidImageSource, InvalidMediaRef, Media, MediaError, MediaRef, MediaRefParts,
    validate_image_source_set,
};

type Mutation = fn(&mut MediaRefParts);

#[test]
fn chunk_responses_accept_only_canonical_literal_json() {
    let digest = sha256_hex(b"GIF89a");
    let raw = format!(
        r#"{{"chunkBase64":"R0lGODlh","totalLength":6,"mimeType":"image/gif","sha256":"{digest}","eof":true,"mediaCount":1}}"#
    );
    let response: MediaChunkResponse = serde_json::from_str(&raw).expect("canonical response");
    assert_eq!(serde_json::to_string(&response).expect("encode"), raw);
    for invalid in [
        raw.replace("chunkBase64", "base64"),
        raw.replace(r#","mediaCount":1"#, ""),
        raw.replace(r#""mediaCount":1"#, r#""mediaCount":1,"offset":0"#),
    ] {
        assert!(
            serde_json::from_str::<MediaChunkResponse>(&invalid).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn media_refs_require_every_identity_field() {
    let mutations: [(Mutation, InvalidMediaRef); 8] = [
        (|p| p.version = 0, InvalidMediaRef::Version),
        (|p| p.message_id = " ".to_owned(), InvalidMediaRef::Identity),
        (|p| p.source_generation_id = -1, InvalidMediaRef::Identity),
        (|p| p.raw_source_log_id = 0, InvalidMediaRef::Identity),
        (|p| p.source_log_id = 0, InvalidMediaRef::Identity),
        (|p| p.chat_id = String::new(), InvalidMediaRef::Identity),
        (|p| p.chat_log_id = String::new(), InvalidMediaRef::Identity),
        (|p| p.kind = "23".to_owned(), InvalidMediaRef::Kind),
    ];
    for (mutate, want) in mutations {
        let mut candidate = parts(MESSAGE_TYPE_PHOTO, 1);
        mutate(&mut candidate);
        assert_eq!(MediaRef::new(candidate), Err(want));
    }
}

#[test]
fn generation_zero_round_trips_but_must_be_present() {
    let legacy = MediaRef::new(MediaRefParts {
        source_generation_id: 0,
        ..parts(MESSAGE_TYPE_PHOTO, 1)
    })
    .expect("generation zero");
    let raw = serde_json::to_string(&legacy).expect("encode");
    assert_eq!(
        raw,
        r#"{"version":1,"messageId":"message-1","sourceGenerationId":0,"rawSourceLogId":2,"sourceLogId":9,"chatId":"11","chatLogId":"12","type":"2","mediaIndex":0,"mediaCount":1}"#
    );
    assert_eq!(MediaRef::parse(&raw), Ok(legacy));
    let missing = raw.replace(r#""sourceGenerationId":0,"#, "");
    assert_eq!(
        MediaRef::parse(&missing),
        Err(InvalidMediaRef::MissingIdentity)
    );
}

#[test]
fn media_ref_json_follows_integer_null_and_member_rules() {
    let raw = serde_json::to_string(&photo_ref()).expect("encode");
    let negative_zero = raw.replace(r#""mediaIndex":0"#, r#""mediaIndex":-0"#);
    assert_eq!(MediaRef::parse(&negative_zero), Ok(photo_ref()));
    let cases = [
        (r#""version":1"#, r#""version":1.0"#, InvalidMediaRef::Json),
        (
            r#""mediaIndex":0"#,
            r#""mediaIndex":0e0"#,
            InvalidMediaRef::Json,
        ),
        (
            r#""mediaIndex":0"#,
            r#""mediaIndex":-0.0"#,
            InvalidMediaRef::Json,
        ),
        (r#""chatId":"11""#, r#""chatId":11"#, InvalidMediaRef::Json),
        (
            r#""type":"2""#,
            r#""type":"2","extra":1"#,
            InvalidMediaRef::Json,
        ),
        (
            r#""type":"2""#,
            r#""type":"2","type":"2""#,
            InvalidMediaRef::Json,
        ),
        (
            r#""chatId":"11""#,
            r#""chatId":null"#,
            InvalidMediaRef::MissingIdentity,
        ),
        (
            r#""mediaCount":1"#,
            r#""mediaCount":null"#,
            InvalidMediaRef::MissingIdentity,
        ),
    ];
    for (from, to, want) in cases {
        let mutated = raw.replace(from, to);
        assert_eq!(MediaRef::parse(&mutated), Err(want), "{mutated}");
    }
    assert_eq!(MediaRef::parse("null"), Err(InvalidMediaRef::Json));
}

#[test]
fn chat_identities_must_be_canonical_positive_decimals() {
    for value in ["0", "01", " 11", "11 ", "+11", "-11", "9223372036854775808"] {
        let chat = MediaRefParts {
            chat_id: value.to_owned(),
            ..parts(MESSAGE_TYPE_PHOTO, 1)
        };
        let log = MediaRefParts {
            chat_log_id: value.to_owned(),
            ..parts(MESSAGE_TYPE_PHOTO, 1)
        };
        assert_eq!(
            MediaRef::new(chat),
            Err(InvalidMediaRef::Identity),
            "{value:?}"
        );
        assert_eq!(
            MediaRef::new(log),
            Err(InvalidMediaRef::Identity),
            "{value:?}"
        );
    }
}

#[test]
fn single_media_kinds_require_index_zero_of_one() {
    for kind in [MESSAGE_TYPE_PHOTO, MESSAGE_TYPE_FILE] {
        assert_eq!(
            MediaRef::new(parts(kind, 2)),
            Err(InvalidMediaRef::SingleMedia)
        );
    }
    assert!(MediaRef::new(parts(MESSAGE_TYPE_MULTI_PHOTO, 10)).is_ok());
    assert_eq!(
        MediaRef::new(parts(MESSAGE_TYPE_MULTI_PHOTO, 11)),
        Err(InvalidMediaRef::IndexCount)
    );
}

#[test]
fn image_source_json_requires_exactly_one_variant() {
    let media_ref = serde_json::to_string(&photo_ref()).expect("encode ref");
    for raw in [
        "{}".to_owned(),
        format!(r#"{{"url":"https://example.test/image.jpg","mediaRef":{media_ref}}}"#),
        format!(r#"{{"media":{media_ref}}}"#),
        r#"{"url":"  "}"#.to_owned(),
        r#"{"url":"https://example.test/image.jpg","mediaRef":null}"#.to_owned(),
        "null".to_owned(),
    ] {
        assert_eq!(ImageSource::parse(&raw), Err(InvalidImageSource), "{raw}");
    }
    let blank_url = format!(r#"{{"url":" ","mediaRef":{media_ref}}}"#);
    assert_eq!(
        ImageSource::parse(&blank_url),
        Ok(ImageSource::Capability(photo_ref()))
    );
    let null_url = format!(r#"{{"url":null,"mediaRef":{media_ref}}}"#);
    assert_eq!(
        ImageSource::parse(&null_url),
        Ok(ImageSource::Capability(photo_ref()))
    );
    let url = ImageSource::url(" https://example.com/a.png ").expect("url");
    assert_eq!(
        serde_json::to_string(&url).expect("encode"),
        r#"{"url":"https://example.com/a.png"}"#
    );
    assert_eq!(ImageSource::url("  "), Err(InvalidImageSource));
}

#[test]
fn source_sets_are_homogeneous() {
    let url = ImageSource::url("https://example.com/a.png").expect("url");
    let photo = ImageSource::Capability(photo_ref());
    assert_eq!(validate_image_source_set(&[]), Err(InvalidImageSource));
    assert_eq!(
        validate_image_source_set(&[url.clone(), url.clone()]),
        Ok(())
    );
    assert_eq!(
        validate_image_source_set(&[url.clone(), photo.clone()]),
        Err(InvalidImageSource)
    );
    assert_eq!(
        validate_image_source_set(&[photo.clone(), url]),
        Err(InvalidImageSource)
    );
    assert_eq!(validate_image_source_set(&[photo]), Ok(()));
}

#[test]
fn multi_photo_sets_are_complete_and_ordered() {
    let multi = |index| ImageSource::Capability(super::support::multi_ref(index));
    assert_eq!(validate_image_source_set(&[multi(0), multi(1)]), Ok(()));
    assert_eq!(
        validate_image_source_set(&[multi(1), multi(0)]),
        Err(InvalidImageSource)
    );
    assert_eq!(
        validate_image_source_set(&[multi(0)]),
        Err(InvalidImageSource)
    );
}

#[test]
fn image_validation_is_opt_in_for_generic_media() {
    let media = |mime: &str, data: &[u8]| Media {
        data: data.to_vec(),
        mime_type: mime.to_owned(),
        sha256_hex: String::new(),
        total: 0,
    };
    for (mime, data) in [
        ("image/jpeg", &[0xff, 0xd8, 0xff, 0x00][..]),
        (
            "image/png",
            &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'][..],
        ),
        ("image/webp", b"RIFFxxxxWEBP"),
        (GIF, b"GIF89a payload"),
    ] {
        assert!(media(mime, data).validate_image().is_ok(), "{mime}");
    }
    for (mime, data) in [
        ("application/pdf", &b"GIF89a payload"[..]),
        ("image/png", b"GIF89a payload"),
        (GIF, b"not a gif"),
    ] {
        assert!(
            matches!(media(mime, data).validate_image(), Err(MediaError::Format)),
            "{mime}"
        );
    }
}
