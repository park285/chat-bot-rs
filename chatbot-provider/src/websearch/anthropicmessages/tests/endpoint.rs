use chatbot_observability::analytics::Provider;

use super::super::{EndpointError, resolve_endpoint};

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
