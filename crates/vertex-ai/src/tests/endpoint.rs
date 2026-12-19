use super::super::{ClientError, base_url};

const DEFAULT: &str = "https://default.example/";

#[test]
fn configured_base_urls_gain_one_trailing_slash() {
    for (raw, want) in [
        ("", DEFAULT),
        ("https://proxy.example/v1", "https://proxy.example/v1/"),
        ("https://proxy.example/v1/", "https://proxy.example/v1/"),
        ("http://[::1]:8443", "http://[::1]:8443/"),
    ] {
        assert_eq!(base_url(raw, DEFAULT).as_deref(), Ok(want), "{raw}");
    }
}

#[test]
fn base_urls_that_parsing_would_rewrite_are_rejected() {
    for raw in [
        "https://viewer@proxy.example",
        "https://proxy.example/v1?x=1",
        "https://proxy.example/v1#frag",
        "https://proxy.example\\@evil.example",
        "https://proxy.example/a\tb",
        " https://proxy.example",
        "https://pro%78y.example",
        "https://127.1",
        "https:proxy.example",
        "ftp://proxy.example",
    ] {
        assert_eq!(base_url(raw, DEFAULT), Err(ClientError::BaseUrl), "{raw:?}");
    }
}
