use super::super::{ClientError, endpoints};

#[test]
fn base_url_endpoints_are_the_urls_the_client_posts_to() {
    for (raw, messages) in [
        ("", "https://api.anthropic.com/v1/messages"),
        (
            " https://proxy.example/base/ ",
            "https://proxy.example/base/v1/messages",
        ),
        (
            "HTTPS://Proxy.Example:8443",
            "https://proxy.example:8443/v1/messages",
        ),
    ] {
        let (posted, counted) = endpoints(raw).unwrap_or_else(|error| panic!("{raw}: {error}"));
        assert_eq!(posted.as_str(), messages, "{raw}");
        assert_eq!(
            counted.as_str(),
            format!("{messages}/count_tokens"),
            "{raw}"
        );
    }
}

#[test]
fn base_urls_that_parsing_would_rewrite_are_rejected() {
    for raw in [
        "https://viewer@proxy.example",
        "https://proxy.example?x=1",
        "https://proxy.example#frag",
        "https://proxy.example\\@evil.example",
        "https://proxy.example/a b",
        "https://pro%78y.example",
        "https://0x7f000001",
        "https:/proxy.example",
        "proxy.example",
        "ftp://proxy.example",
    ] {
        assert_eq!(endpoints(raw).err(), Some(ClientError::BaseUrl), "{raw}");
    }
}
