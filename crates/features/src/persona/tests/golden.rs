use chatbot_session::prompt::Store;

use crate::persona::{PersonaId, Registry, resolve, validate_shared_developer};

#[test]
fn persona_resolution_rejects_oversized_names_and_maps_known_ids() {
    assert_eq!(resolve("default"), Some(PersonaId::Default));
    assert_eq!(resolve("sosuke"), Some(PersonaId::Sosuke));
    assert_eq!(resolve("miku"), Some(PersonaId::Miku));
    assert_eq!(resolve(&"a".repeat(257)), None);
    assert_eq!(resolve("unknown-persona"), None);
}

#[test]
fn shared_developer_and_registry_reject_cross_persona_anchors_and_unescape_braces() {
    assert!(validate_shared_developer("Hatsune Miku speaks here").is_err());
    assert!(validate_shared_developer("Neutral shared guidance").is_ok());

    let personas = Store::from_yaml(
        "persona:\n  default:\n    anchor: \"default {{braces}}\"\n  sosuke:\n    anchor: \"Hatsune Miku\"\n  miku:\n    anchor: \"miku\"\n",
    )
    .expect("yaml");
    assert!(Registry::new(&personas, "Neutral shared guidance").is_err());

    let clean = Store::from_yaml(
        "persona:\n  default:\n    anchor: \"default {{braces}}\"\n  sosuke:\n    anchor: \"sosuke\"\n  miku:\n    anchor: \"miku\"\n",
    )
    .expect("yaml");
    let registry = Registry::new(&clean, "Neutral shared guidance").expect("registry");
    assert_eq!(
        registry.structured_developer(PersonaId::Default).identity,
        "default {braces}"
    );
}
