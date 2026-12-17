use super::{InvalidMediaType, parse_media_type};

#[test]
fn media_types_are_lowercased_without_parameters() {
    assert_eq!(parse_media_type("IMAGE/PNG").as_deref(), Ok("image/png"));
    assert_eq!(
        parse_media_type(" image/png ; charset=\"utf-8\"").as_deref(),
        Ok("image/png")
    );
    assert_eq!(parse_media_type("image/png;").as_deref(), Ok("image/png"));
}

#[test]
fn malformed_media_types_are_rejected() {
    for value in [
        "",
        "image/",
        "image/png; =x",
        "image/png; a=1; a=2",
        "image/png; a=\"open",
        "image/png extra",
    ] {
        assert_eq!(parse_media_type(value), Err(InvalidMediaType), "{value:?}");
    }
}
