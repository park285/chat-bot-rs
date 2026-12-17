use super::source_hostname;

#[test]
fn labels_show_the_host_as_typed() {
    for (raw, want) in [
        ("https://www.Example.com/a", "example.com"),
        ("  https://example.com./  ", "example.com"),
        ("https://viewer@example.com/", "example.com"),
        ("https://%ED%95%9C%EA%B5%AD.kr/", "한국.kr"),
        ("https://한국.kr/", "한국.kr"),
        ("data://%ED%95%9C%EA%B5%AD.kr/x", "한국.kr"),
        ("https://[::1]:8443/", "::1"),
        ("https://example.com/a#frag\u{1}", "example.com"),
        ("rediss://LOCALHOST/a\\b", "localhost"),
    ] {
        assert_eq!(source_hostname(raw), want, "{raw:?}");
    }
}

#[test]
fn labels_are_empty_when_the_url_does_not_parse_as_typed() {
    for raw in [
        "https://ex%61mple.com/",
        "https://%31%32%37.0.0.1/",
        "https://example.com/%zz",
        "https://example.com/#%zz",
        "https://%zz@example.com/",
        "https://exa\tmple.com/",
        "https://evil.example\\@good.example/",
        "https://a`b.example/",
        "https://999.1.1.1/",
        "https://[fe80::1%25eth0]/",
        "https://example.com:99999/",
        "//example.com/a",
        "https://us er@example.com/",
    ] {
        assert_eq!(source_hostname(raw), "", "{raw:?}");
    }
}
