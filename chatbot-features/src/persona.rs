mod registry;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::LazyLock;

use chatbot_platform::plaintext;

pub use registry::{
    DeveloperParts, Registry, RegistryError, SharedDeveloperError, validate_shared_developer,
};

const MAX_NAME_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PersonaId {
    #[default]
    Default,
    Sosuke,
    Miku,
}

impl PersonaId {
    pub const ALL: [Self; 3] = [Self::Default, Self::Sosuke, Self::Miku];

    pub const fn stored(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Sosuke => "sosuke",
            Self::Miku => "miku",
        }
    }

    pub fn from_stored(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|persona| persona.stored() == id)
    }

    pub fn from_config_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|persona| persona.config_key() == key)
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Default => "카푸봇",
            Self::Sosuke => "Aizen Sousuke",
            Self::Miku => "Hatsune Miku",
        }
    }

    pub const fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Default => &["기본", "카푸봇", "default", "kapubot", "capubot"],
            Self::Sosuke => &[
                "소스케",
                "아이젠",
                "아이젠 소스케",
                "藍染惣右介",
                "sosuke",
                "aizen",
            ],
            Self::Miku => &[
                "미쿠",
                "하츠네 미쿠",
                "하츠네미쿠",
                "ミク",
                "初音ミク",
                "miku",
            ],
        }
    }

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sosuke => "sosuke",
            Self::Miku => "miku",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Default => 0,
            Self::Sosuke => 1,
            Self::Miku => 2,
        }
    }
}

static ALIASES: LazyLock<HashMap<String, PersonaId>> = LazyLock::new(|| {
    PersonaId::ALL
        .into_iter()
        .flat_map(|persona| {
            std::iter::once(persona.display_name())
                .chain(persona.aliases().iter().copied())
                .map(move |alias| (normalize(alias), persona))
        })
        .collect()
});

pub fn resolve(name: &str) -> Option<PersonaId> {
    if name.len() > MAX_NAME_BYTES {
        return None;
    }
    ALIASES.get(&normalize(name)).copied()
}

fn normalize(name: &str) -> String {
    plaintext::lower(name.trim())
}
