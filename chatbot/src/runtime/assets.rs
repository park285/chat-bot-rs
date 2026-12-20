use std::path::Path;
use std::sync::Arc;

use chatbot_features::{persona, skill};
use chatbot_provider::config;
use chatbot_session::messages::{self, Catalog};
use chatbot_session::prompt::Store;

use super::error::StageError;

const STATIC_PROMPTS: &[&str] = &[
    "bot.system",
    "bot.structured.system",
    "bot.structured.developer",
    "bot.final_output_rules",
    "chat_summary.system",
    "chat_summary.developer",
];

const DYNAMIC_PROMPTS: &[&str] = &["bot.structured.time_context", "chat_summary.user"];

const GUIDANCE_PROMPTS: &[&str] = &[
    "bot.structured.developer_guidance.context",
    "bot.structured.developer_guidance.constraints",
];

const STRUCTURED_DEVELOPER: &str = "bot.structured.developer";
const IMAGE_SYSTEM: &str = "image_generation.system";
const IMAGE_REFRESH: &str = "image_generation.edit_refresh_user";
const IMAGE_REFRESH_VARIABLES: &[&str] = &["previous", "latest"];

#[derive(Clone)]
pub struct Assets {
    pub messages: Arc<Catalog>,
    pub prompts: Arc<Store>,
    pub personas: Arc<Store>,
    pub skills: Arc<skill::Registry>,
}

impl Assets {
    pub(super) async fn load(config: &config::Config) -> Result<Self, StageError> {
        let paths = &config.assets;
        let (messages, prompts) = stores(config)
            .await
            .map_err(|error| StageError::wrap("load bot stores", error))?;
        let personas = personas(&paths.personas, &prompts)
            .map_err(|error| StageError::wrap("load persona registry", error))?;
        let skills = skills(&paths.skills_dir)
            .map_err(|error| StageError::wrap("load skill registry", error))?;
        Ok(Self {
            messages: Arc::new(messages),
            prompts: Arc::new(prompts),
            personas: Arc::new(personas),
            skills: Arc::new(skills),
        })
    }
}

async fn stores(config: &config::Config) -> Result<(Catalog, Store), StageError> {
    let paths = &config.assets;
    let path = messages::database_path(&config.state_db_path)
        .map_err(|error| StageError::wrap("resolve SQLite messages", error))?;
    let messages = Catalog::open(&path)
        .await
        .map_err(|error| StageError::wrap("open SQLite messages", error))?;
    let prompts = Store::from_path(&paths.prompts)
        .map_err(|error| StageError::wrap("load prompts", error))?;
    require_prompts(&prompts)?;
    Ok((messages, prompts))
}

pub(super) fn require_prompts(prompts: &Store) -> Result<(), StageError> {
    prompts
        .require_instructions(STATIC_PROMPTS)
        .map_err(|error| StageError::wrap("require static bot prompts", error))?;
    prompts
        .require(DYNAMIC_PROMPTS)
        .map_err(|error| StageError::wrap("require dynamic bot prompts", error))?;
    prompts.require(GUIDANCE_PROMPTS).map_err(|error| {
        StageError::wrap(
            "require answer guidance prompts",
            StageError::wrap("require answer guidance prompts", error),
        )
    })?;
    prompts
        .require_instructions(&[IMAGE_SYSTEM])
        .map_err(|error| {
            StageError::wrap(
                "require image generation prompts",
                StageError::wrap("require image generation system prompt", error),
            )
        })?;
    prompts
        .require_variables(IMAGE_REFRESH, IMAGE_REFRESH_VARIABLES)
        .map_err(|error| {
            StageError::wrap(
                "require image generation prompts",
                StageError::wrap("require image refresh prompt", error),
            )
        })
}

fn personas(path: &Path, prompts: &Store) -> Result<Store, StageError> {
    let store = Store::from_path(path).map_err(|error| StageError::wrap("load personas", error))?;
    let developer = prompts
        .instruction(STRUCTURED_DEVELOPER)
        .map_err(|error| StageError::wrap("read bot structured developer prompt", error))?;
    persona::Registry::new(&store, &developer)
        .map_err(|error| StageError::wrap("build persona registry", error))?;
    Ok(store)
}

fn skills(dir: &Path) -> Result<skill::Registry, StageError> {
    let raw = dir.to_string_lossy();
    if raw.trim().is_empty() {
        return skill::Registry::new(Vec::new())
            .map_err(|error| StageError::wrap("build empty skill registry", error));
    }
    skill::Registry::load_dir(&raw).map_err(|error| StageError::wrap("load skill directory", error))
}
