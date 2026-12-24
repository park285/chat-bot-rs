use crate::persona::{PersonaId, resolve};

use super::super::MAX_NAME_BYTES;

#[test]
fn resolves_aliases_ignoring_case_and_padding() {
    for (name, persona) in [
        ("기본", PersonaId::Default),
        ("카푸봇", PersonaId::Default),
        ("default", PersonaId::Default),
        ("KapuBot", PersonaId::Default),
        ("Capubot", PersonaId::Default),
        ("\u{212a}apubot", PersonaId::Default),
        ("소스케", PersonaId::Sosuke),
        ("아이젠", PersonaId::Sosuke),
        ("아이젠 소스케", PersonaId::Sosuke),
        ("藍染惣右介", PersonaId::Sosuke),
        ("Aizen Sousuke", PersonaId::Sosuke),
        ("sosuke", PersonaId::Sosuke),
        ("AIZEN", PersonaId::Sosuke),
        ("  아이젠  ", PersonaId::Sosuke),
        ("미쿠", PersonaId::Miku),
        ("하츠네 미쿠", PersonaId::Miku),
        ("hatsune miku", PersonaId::Miku),
        ("하츠네미쿠", PersonaId::Miku),
        ("ミク", PersonaId::Miku),
        ("初音ミク", PersonaId::Miku),
        ("MiKu", PersonaId::Miku),
        ("\u{3000}miku\n", PersonaId::Miku),
        ("메스가키", PersonaId::Mesugaki),
        ("メスガキ", PersonaId::Mesugaki),
        ("  MesuGaki  ", PersonaId::Mesugaki),
    ] {
        assert_eq!(resolve(name), Some(persona), "{name:?}");
    }
}

#[test]
fn rejects_unknown_names() {
    for name in [
        "",
        "   ",
        "루피",
        "mik",
        "ＭＩＫＵ",
        "hatsune  miku",
        "default\0",
    ] {
        assert_eq!(resolve(name), None, "{name:?}");
    }
}

#[test]
fn display_names_follow_stored_ids() {
    for (stored, display) in [
        ("", "카푸봇"),
        ("sosuke", "Aizen Sousuke"),
        ("miku", "Hatsune Miku"),
        ("mesugaki", "메스가키"),
        ("nobody", "카푸봇"),
    ] {
        let persona = PersonaId::from_stored(stored).unwrap_or_default();
        assert_eq!(persona.display_name(), display, "{stored:?}");
    }
}

#[test]
fn every_name_resolves_to_its_own_persona() {
    for persona in PersonaId::ALL {
        assert_eq!(PersonaId::from_stored(persona.stored()), Some(persona));
        assert_eq!(
            PersonaId::from_config_key(persona.config_key()),
            Some(persona)
        );
        assert_eq!(resolve(persona.display_name()), Some(persona));
        assert_ne!(persona.aliases(), [] as [&str; 0]);
        for alias in persona.aliases() {
            assert_eq!(resolve(alias), Some(persona), "{alias:?}");
        }
    }
}

#[test]
fn choices_list_default_first() {
    let choices = PersonaId::ALL.map(PersonaId::display_name).join(" / ");
    assert_eq!(choices.split(" / ").next(), Some("카푸봇"));
}

#[test]
fn names_over_the_byte_limit_are_rejected_before_trimming() {
    let fitting = format!("{}miku", " ".repeat(MAX_NAME_BYTES - 4));
    assert_eq!(resolve(&fitting), Some(PersonaId::Miku));
    let padded = format!(" {fitting}");
    assert_eq!(resolve(&padded), None);
    assert_eq!(resolve(&"miku".repeat(1 << 18)), None);
}
