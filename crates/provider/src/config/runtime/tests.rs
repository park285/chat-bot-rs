use std::time::Duration;

use super::{AnthropicSearch, Secret};

const INVALID: &str = "WEB_SEARCH_ANTHROPIC_BASE_URL must be a valid http(s) URL";

fn problems(base_url: &str) -> Vec<String> {
    AnthropicSearch {
        base_url: base_url.to_owned(),
        api_key: Secret::new("search-key".to_owned()),
        model: "search-model".to_owned(),
        max_uses: 3,
        grounding_timeout: Duration::from_secs(1),
    }
    .problems()
}

#[test]
fn base_url_validation_uses_the_client_endpoint_rules() {
    for raw in [
        "https://viewer@search.example",
        "https://search.example/v1?x=1",
        "https://search.example/v1#",
        "https://search.example\\@evil.example",
        "https://search.example/a\tb",
        "https://search.example/a b",
        "https://sea%72ch.example",
        "https://0x7f000001",
        "https://ｓearch.example",
        "https:/search.example",
        "https://search.example/a%zz",
    ] {
        assert_eq!(problems(raw), [INVALID], "{raw:?}");
    }
    for raw in [
        "https://search.example/v1",
        "http://[::1]:8443/v1",
        "https://Search.Example/검색",
    ] {
        assert!(problems(raw).is_empty(), "{raw}");
    }
}
