use std::sync::Arc;

use chatbot_draw::{Creator, ImageSettings};
use chatbot_features::promptcomposer::Composer;
use chatbot_features::questionhelp::Help;
use chatbot_features::response::{LabelCatalog, Renderer};
use chatbot_provider::config::{self, Config, ImageProvider};
use chatbot_session::prompt::SchemaStore;
use serde_json::{Map, Value};

use crate::runtime::error::StageError;
use crate::runtime::{assets::Assets, clients::Clients};
use chatbot_guard::promptguard::BlockingGuard;

type Schema = Map<String, Value>;

const BOT_SCHEMA: &str = "bot";
const DRAW_PROVIDER_REQUIRED: &str =
    "build image runtime: image generation requires an OpenAI Responses provider";
const GEMINI_DRAW_PROVIDER_REQUIRED: &str =
    "build image runtime: image generation requires a Gemini or Vertex AI client";

pub(super) struct Loaded {
    pub creator: Option<Arc<Creator>>,
    pub schema: Schema,
    pub renderer: Arc<Renderer>,
    pub composer: Arc<Composer>,
    pub help: Help,
}

impl Loaded {
    pub(super) fn read(
        config: &Config,
        clients: &Clients,
        assets: &Assets,
        guard: &BlockingGuard,
    ) -> Result<Self, StageError> {
        let creator = creator(config, clients)?;
        let (schema, renderer) = structured(&config.assets)?;
        let composer = Composer::new(
            Arc::clone(&assets.prompts),
            &assets.personas,
            assets.skills.developer_prompt(),
            guard.clone(),
        )
        .map_err(|error| {
            StageError::wrap(
                "build bot core",
                StageError::wrap("create prompt composer", error),
            )
        })?;
        let help = Help::embedded().map_err(|error| {
            StageError::wrap(
                "build bot core",
                StageError::wrap("load question help", error),
            )
        })?;
        Ok(Self {
            creator,
            schema,
            renderer: Arc::new(renderer),
            composer: Arc::new(composer),
            help,
        })
    }
}

fn creator(config: &Config, clients: &Clients) -> Result<Option<Arc<Creator>>, StageError> {
    if !config.workers.draw.enabled {
        return Ok(None);
    }
    let image = &config.image;
    let thinking_level = image.generation_thinking_level().ok_or_else(|| {
        StageError::leaf("IMAGE_GENERATION_THINKING_LEVEL must be minimal, medium, or high")
    })?;
    let settings = ImageSettings {
        model: image.generation_model.clone(),
        edit_model: image.edit_model.clone(),
        size: image.size.clone(),
        aspect_ratio: image.aspect_ratio.clone(),
        thinking_level,
        quality: image.quality.clone(),
        moderation: image.moderation.clone(),
        grounding_timeout: image.grounding_timeout,
    };
    match image.provider {
        ImageProvider::OpenAi => {
            let (Some(images), Some(grounding)) = (&clients.openai, &clients.image_grounding)
            else {
                return Err(StageError::leaf(DRAW_PROVIDER_REQUIRED));
            };
            Ok(Some(Arc::new(Creator::new(
                Arc::clone(images),
                Arc::clone(grounding),
                settings,
            ))))
        }
        ImageProvider::Gemini | ImageProvider::Vertex => {
            let Some(client) = &clients.gemini_image else {
                return Err(StageError::leaf(GEMINI_DRAW_PROVIDER_REQUIRED));
            };
            Ok(Some(Arc::new(Creator::gemini(
                Arc::clone(client),
                settings,
            ))))
        }
    }
}

fn structured(paths: &config::Assets) -> Result<(Schema, Renderer), StageError> {
    let schemas = SchemaStore::from_dir(&paths.response_schema_dir)
        .map_err(|error| structured_failed("load schema store", error))?;
    let schema = schemas
        .load(BOT_SCHEMA)
        .map_err(|error| structured_failed("load bot schema", error))?;
    let labels = LabelCatalog::load(&paths.ui_labels)
        .map_err(|error| structured_failed("load response labels", error))?;
    let renderer = Renderer::load(&paths.response_renderer, labels)
        .map_err(|error| structured_failed("load response renderer", error))?;
    Ok((schema, renderer))
}

fn structured_failed<E: std::error::Error + Send + Sync + 'static>(
    stage: &'static str,
    error: E,
) -> StageError {
    StageError::wrap(
        "build bot core",
        StageError::wrap(
            "build structured output runtime",
            StageError::wrap(stage, error),
        ),
    )
}

#[cfg(test)]
mod tests;
