use chatbot_session::prompt::{PromptError, Store};
use thiserror::Error;

use super::PersonaId;

const ROLE_PREFIX: &str = "역할:";
const ANCHOR_FIELD: &str = "anchor";
const PERSONA_ROOT: &str = "persona";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeveloperParts {
    pub identity: String,
    pub shared: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    structured_developer: [DeveloperParts; PersonaId::ALL.len()],
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SharedDeveloperError {
    #[error("shared developer prompt is blank")]
    Blank,
    #[error(
        "shared developer prompt must not embed a persona role prefix {:?}",
        ROLE_PREFIX
    )]
    RolePrefix,
    #[error("shared developer prompt must not embed persona identity {0:?}")]
    NamesPersona(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum RegistryError {
    #[error("validate persona shared developer prompt")]
    Shared(#[source] SharedDeveloperError),
    #[error("validate persona keys")]
    Keys(#[source] PromptError),
    #[error("validate persona keys: persona keys = {0:?}, want {expected:?}", expected = expected_keys())]
    PersonaKeys(Vec<String>),
    #[error(
        "validate persona keys: persona {persona:?} keys = {fields:?}, want [{:?}]",
        ANCHOR_FIELD
    )]
    PersonaFields {
        persona: String,
        fields: Vec<String>,
    },
    #[error("load persona anchor")]
    Anchor(#[source] PromptError),
    #[error("load persona anchor {0:?}: anchor is empty")]
    BlankAnchor(String),
    #[error("load persona anchor {key:?}: anchor names another persona {name:?}")]
    AnchorNamesOtherPersona { key: String, name: &'static str },
}

impl Registry {
    pub fn new(personas: &Store, shared_structured_developer: &str) -> Result<Self, RegistryError> {
        let shared = validate_shared_developer(shared_structured_developer)
            .map_err(RegistryError::Shared)?;
        validate_keys(personas)?;
        let part = |persona| {
            load_anchor(personas, persona).map(|identity| DeveloperParts {
                identity,
                shared: shared.to_owned(),
            })
        };
        Ok(Self {
            structured_developer: [
                part(PersonaId::Default)?,
                part(PersonaId::Sosuke)?,
                part(PersonaId::Miku)?,
                part(PersonaId::Mesugaki)?,
            ],
        })
    }

    pub const fn structured_developer(&self, persona: PersonaId) -> &DeveloperParts {
        &self.structured_developer[persona.index()]
    }
}

pub fn validate_shared_developer(developer: &str) -> Result<&str, SharedDeveloperError> {
    let shared = developer.trim();
    if shared.is_empty() {
        return Err(SharedDeveloperError::Blank);
    }
    if shared.starts_with(ROLE_PREFIX) {
        return Err(SharedDeveloperError::RolePrefix);
    }
    match PersonaId::ALL
        .into_iter()
        .map(PersonaId::display_name)
        .find(|name| shared.contains(name))
    {
        Some(name) => Err(SharedDeveloperError::NamesPersona(name)),
        None => Ok(shared),
    }
}

fn expected_keys() -> Vec<&'static str> {
    let mut keys = PersonaId::ALL.map(PersonaId::config_key).to_vec();
    keys.sort_unstable();
    keys
}

fn validate_keys(personas: &Store) -> Result<(), RegistryError> {
    let actual = personas
        .child_keys(PERSONA_ROOT)
        .map_err(RegistryError::Keys)?;
    if actual != expected_keys() {
        return Err(RegistryError::PersonaKeys(
            actual.into_iter().map(str::to_owned).collect(),
        ));
    }
    for persona in PersonaId::ALL.map(PersonaId::config_key) {
        let fields = personas
            .child_keys(&format!("{PERSONA_ROOT}.{persona}"))
            .map_err(RegistryError::Keys)?;
        if fields != [ANCHOR_FIELD] {
            return Err(RegistryError::PersonaFields {
                persona: persona.to_owned(),
                fields: fields.into_iter().map(str::to_owned).collect(),
            });
        }
    }
    Ok(())
}

fn load_anchor(personas: &Store, persona: PersonaId) -> Result<String, RegistryError> {
    let key = format!("{PERSONA_ROOT}.{}.{ANCHOR_FIELD}", persona.config_key());
    let anchor = personas.instruction(&key).map_err(RegistryError::Anchor)?;
    let anchor = anchor.trim();
    if anchor.is_empty() {
        return Err(RegistryError::BlankAnchor(key));
    }
    if let Some(name) = PersonaId::ALL
        .into_iter()
        .filter(|other| *other != persona)
        .map(PersonaId::display_name)
        .find(|name| anchor.contains(name))
    {
        return Err(RegistryError::AnchorNamesOtherPersona { key, name });
    }
    Ok(anchor.to_owned())
}
