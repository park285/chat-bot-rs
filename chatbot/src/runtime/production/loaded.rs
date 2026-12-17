use std::sync::Arc;

use chatbot_features::draw::{Creator, ImageSettings};
use chatbot_features::promptcomposer::Composer;
use chatbot_features::questionhelp::Help;
use chatbot_features::response::{LabelCatalog, Renderer};
use chatbot_provider::config::{self, Config, ImageProvider};
use chatbot_state::prompt::SchemaStore;
use serde_json::{Map, Value};

use super::builder::Builder;
use crate::runtime::Clients;
use crate::runtime::error::StageError;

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
    pub(super) fn read(builder: &Builder<'_>) -> Result<Self, StageError> {
        let creator = creator(builder.config(), builder.clients())?;
        let (schema, renderer) = structured(&builder.config().assets)?;
        let assets = builder.assets();
        let composer = Composer::new(
            Arc::clone(&assets.prompts),
            &assets.personas,
            assets.skills.developer_prompt(),
            builder.guard().clone(),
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
mod tests {
    use crate::runtime::tests::clients::{build, fixture, load};
    use chatbot_platform::observability::Metrics;
    use std::sync::Arc;

    #[tokio::test]
    async fn openai_creator_accepts_an_unused_gemini_thinking_level() {
        let mut ignored = fixture();
        ignored
            .set("IMAGE_PROVIDER", "openai")
            .set("IMAGE_GENERATION_THINKING_LEVEL", "low");
        let mut config = load(&ignored);
        let metrics = Arc::new(Metrics::default());
        let clients = build(&config, &metrics).await.expect("assemble clients");
        assert!(super::creator(&config, &clients).expect("openai").is_some());
        config.workers.draw.enabled = false;
        assert!(
            super::creator(&config, &clients)
                .expect("disabled")
                .is_none()
        );
    }
}
