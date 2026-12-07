use std::path::Path;
use std::sync::Arc;

use super::error::StageError;
use crate::bot::{persona, skill};
use crate::config;
use crate::messages::Catalog;
use crate::prompt::Store;

const MESSAGE_KEYS: &[&str] = &[
    "bot.usage",
    "bot.status.dashboard",
    "bot.thread.enabled",
    "bot.thread.disabled",
    "bot.thread.toggle_failed",
    "bot.persona.status",
    "bot.persona.changed",
    "bot.persona.unknown",
    "bot.persona.change_failed",
    "bot.persona.status_failed",
    "bot.admin.usage",
    "bot.reset.done",
    "bot.hangang.error",
    "bot.stock.usage",
    "bot.stock.disabled",
    "bot.stock.invalid_query",
    "bot.stock.not_found",
    "bot.stock.ambiguous",
    "bot.stock.insufficient_data",
    "bot.stock.ip_forbidden",
    "bot.stock.rate_limited",
    "bot.stock.unavailable",
    "bot.chat_summary.progress",
    "bot.chat_summary.empty",
    "bot.errors.generation_failed",
    "bot.errors.video_generation_failed",
    "bot.errors.queue_full",
    "bot.errors.safety_blocked",
    "bot.errors.template_failed",
    "bot.errors.session_reset_failed",
    "bot.errors.answer_blocked",
    "bot.errors.already_processing",
    "bot.image.usage",
    "bot.image.waiting",
    "bot.image.download_failed",
    "bot.image.vision_unavailable",
    "bot.draw.usage",
    "bot.draw.accepted",
    "bot.draw.edit_accepted",
    "bot.draw.queue_full",
    "bot.draw.unavailable",
    "bot.draw.failed",
    "bot.draw.no_image",
    "bot.draw.outcome_unknown",
    "bot.draw.quota_unavailable",
    "bot.draw.quota_exceeded",
    "bot.draw.quota_remaining",
    "bot.admin.errors.disabled",
    "bot.admin.errors.room_only",
    "bot.admin.errors.forbidden",
    "bot.admin.errors.invalid",
    "bot.admin.errors.rate_limited",
    "bot.admin.errors.unavailable",
    "bot.notify.progress",
    "bot.notify.progress_extended",
    "bot.convert.usage",
    "bot.session.list_empty",
    "bot.session.list_header",
    "bot.session.list_footer",
    "bot.session.load_done",
    "bot.session.new_done",
    "bot.session.delete_done",
    "bot.session.pin_done",
    "bot.session.unpin_done",
    "bot.session.compressing",
    "bot.session.errors.unavailable",
    "bot.session.errors.not_found",
    "bot.session.errors.invalid_number",
    "bot.session.errors.already_current",
    "bot.session.errors.list_failed",
    "bot.session.errors.load_failed",
    "bot.session.errors.pinned_limit",
    "bot.session.errors.delete_retry_required",
    "bot.session.errors.deleted_active",
];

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
    "bot.structured.developer_guidance.desired_output",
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
    pub(super) fn load(paths: &config::Assets) -> Result<Self, StageError> {
        let (messages, prompts) =
            stores(paths).map_err(|error| StageError::wrap("load bot stores", error))?;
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

fn stores(paths: &config::Assets) -> Result<(Catalog, Store), StageError> {
    let messages = Catalog::from_path(&paths.messages.to_string_lossy())
        .map_err(|error| StageError::wrap("load messages", error))?;
    messages
        .require(MESSAGE_KEYS)
        .map_err(|error| StageError::wrap("require bot messages", error))?;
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
