use super::safe_url;

#[test]
fn https_links_keep_their_typed_serialization() {
    for (raw, want) in [
        ("https://x.example", "https://x.example"),
        ("https://x.example/a b", "https://x.example/a%20b"),
        (
            "https://EXAMPLE.com/%7Euser/ä?q=한국어#frag ment",
            "https://EXAMPLE.com/~user/%C3%A4?q=한국어#frag%20ment",
        ),
        ("https://한국.kr/a", "https://%ED%95%9C%EA%B5%AD.kr/a"),
        (
            "https://%ED%95%9C%EA%B5%AD.kr/a",
            "https://%ED%95%9C%EA%B5%AD.kr/a",
        ),
        (
            "mailto:a@b.example?subject=hi there",
            "mailto:a@b.example?subject=hi there",
        ),
    ] {
        assert_eq!(safe_url(raw, "href").as_deref(), Some(want), "{raw}");
    }
    assert_eq!(safe_url("#section", "href").as_deref(), Some("#section"));
    assert_eq!(safe_url("#section", "src"), None);
}

#[test]
fn links_the_client_would_read_differently_are_dropped() {
    for raw in [
        "https://viewer@x.example/",
        "https://@x.example/",
        "https://x.example\\@evil.example/",
        "https://x.example/a\tb",
        "https://x.example/#frag\u{7f}",
        "mailto://viewer@x.example",
        "https://999.1.1.1/",
        "https://[fe80::1%25eth0]/",
        "https://x.example:65536/",
        "https://xn--zz.example/",
        "https:/x.example/a",
        "//x.example/a",
        "javascript:void(0)",
    ] {
        assert_eq!(safe_url(raw, "href"), None, "{raw:?}");
    }
}
