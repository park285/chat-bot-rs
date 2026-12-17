use chatbot_features::media::validate_image_download_url;
use chatbot_platform::analytics::Provider;
use chatbot_platform::valkey::{Settings, Target};
use chatbot_platform::weburl::http_endpoint;
use chatbot_provider::ai::Citation;
use chatbot_provider::websearch::anthropicmessages::{EndpointError, resolve_endpoint};
use chatbot_provider::websearch::{normalize_sources, valid_source_url};
use chatbot_provider::youtube::{Error, canonical_url};

#[test]
fn youtube_canonical_urls_enforce_host_and_id_boundaries() {
    assert_eq!(
        canonical_url("https://youtu.be/dQw4w9WgXcQ"),
        Ok("https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_owned())
    );
    assert_eq!(
        canonical_url("https://example.com/watch?v=dQw4w9WgXcQ"),
        Err(Error::NotVideo)
    );
    assert_eq!(
        canonical_url("https://www.youtube.com/watch?v=short"),
        Err(Error::InvalidVideoUrl)
    );
}

#[test]
fn websearch_urls_enforce_public_https_and_normalization() {
    assert!(valid_source_url("https://example.com/article"));
    assert!(!valid_source_url("http://127.0.0.1/private"));
    assert!(!valid_source_url("https://[fe80::1%25eth0]/"));
    let normalized = normalize_sources(&[Citation {
        title: String::new(),
        url: "https://example.com/path".to_owned(),
    }]);
    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized[0].title, "example.com");
}

#[test]
fn media_urls_enforce_https_and_host_allowlist() {
    assert!(validate_image_download_url("https://dn-m.talk.kakao.com/talkm/img.jpg").is_ok());
    for invalid in [
        "http://dn-m.talk.kakao.com/talkm/img.jpg",
        "https://user@dn-m.talk.kakao.com/img.jpg",
        "https://evil.example/img.jpg",
    ] {
        assert!(validate_image_download_url(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn valkey_urls_parse_tls_database_and_reject_http() {
    let target = Target::parse(&Settings {
        url: "rediss://valkey.example:6380/2",
        ..Settings::default()
    })
    .expect("valid rediss");
    assert_eq!(target.endpoint(), "valkey.example:6380");
    assert_eq!(target.database(), 2);
    assert!(target.uses_tls());
    assert_eq!(target.server_name(), Some("valkey.example"));
    assert!(
        Target::parse(&Settings {
            url: "http://valkey.example:6379/0",
            ..Settings::default()
        })
        .is_err()
    );
}

#[test]
fn anthropic_endpoints_resolve_valid_url() {
    let (endpoint, provider) = resolve_endpoint("https://api.anthropic.com").expect("anthropic");
    assert_eq!(provider, Provider::Anthropic);
    assert!(endpoint.as_str().starts_with("https://api.anthropic.com"));
}

#[test]
fn anthropic_endpoints_reject_invalid_urls() {
    assert!(matches!(
        resolve_endpoint("# Guide"),
        Err(EndpointError::Parse(_))
    ));
    assert!(matches!(
        resolve_endpoint("https://api.anthropic.com/v1?"),
        Err(EndpointError::QueryOrFragment)
    ));
    assert!(matches!(
        resolve_endpoint("https://user@api.anthropic.com/v1"),
        Err(EndpointError::Credentials)
    ));
}

#[test]
fn http_endpoint_normalizes_and_rejects_dot_segments() {
    assert!(http_endpoint("https://API.Example:443/v1").is_ok());
    assert!(http_endpoint("https://api.example/a/../b").is_err());
}
