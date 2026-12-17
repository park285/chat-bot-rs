#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use chatbot_platform::weburl;
use iris_client::TransportKind;

use super::ai::Chat;
use super::reader::Reader;
use super::workers::Draw;
use super::{ChatProvider, Secret, at_least_one, failed, non_zero};

pub const DEFAULT_GEMINI_IMAGE_MODEL: &str = "gemini-nano-banana-3";
pub const DEFAULT_GEMINI_IMAGE_SIZE: &str = "2K";
pub const DEFAULT_IMAGE_THINKING_LEVEL: &str = "medium";
pub const DEFAULT_IMAGE_GENERATION_MODEL: &str = super::DEFAULT_CHAT_MODEL;
pub const DEFAULT_IMAGE_EDIT_MODEL: &str = "gpt-image-2";
pub const DEFAULT_IMAGE_GENERATION_SIZE: &str = "1024x1536";
pub const DEFAULT_IMAGE_GENERATION_QUALITY: &str = "high";
pub const DEFAULT_IMAGE_GENERATION_MODERATION: &str = "low";
const IMAGE_MIN_PIXELS: u64 = 655_360;
const IMAGE_MAX_PIXELS: u64 = 8_294_400;
const IMAGE_MAX_SIDE: u64 = 3_840;
const IMAGE_MAX_RATIO: u64 = 3;
const GEMINI_CUSTOM_MIN_PIXELS: u64 = 262_144;
const GEMINI_CUSTOM_MAX_PIXELS: u64 = 4_194_304;
const GEMINI_CUSTOM_MIN_SIDE: u64 = 16;
const GEMINI_CUSTOM_MAX_SIDE: u64 = 4_096;
const GEMINI_CUSTOM_MAX_RATIO: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageProvider {
    Gemini,
    Vertex,
    OpenAi,
}

impl ImageProvider {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "gemini" => Some(Self::Gemini),
            "vertex" => Some(Self::Vertex),
            "openai" => Some(Self::OpenAi),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::Vertex => "vertex",
            Self::OpenAi => "openai",
        }
    }
}

impl fmt::Display for ImageProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct H3Server {
    pub addr: String,
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

impl H3Server {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            addr: reader.string("CHATBOTRS_H3_ADDR", ":31001"),
            cert_file: reader.path("CHATBOTRS_H3_CERT_FILE", ""),
            key_file: reader.path("CHATBOTRS_H3_KEY_FILE", ""),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        failed(&[
            (
                !self.cert_file.as_os_str().is_empty(),
                "CHATBOTRS_H3_CERT_FILE is required",
            ),
            (
                !self.key_file.as_os_str().is_empty(),
                "CHATBOTRS_H3_KEY_FILE is required",
            ),
        ])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrisClient {
    pub base_url: String,
    pub transport: TransportKind,
    pub h3_ca_file: Option<PathBuf>,
    pub h3_server_name: String,
    pub bot_token: Secret,
    pub timeout: Duration,
}

impl IrisClient {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let base_url = reader.string("IRIS_BASE_URL", "");
        let raw_transport = reader.string("IRIS_TRANSPORT", TransportKind::H3.as_str());
        let transport = TransportKind::parse(&raw_transport).unwrap_or_else(|_| {
            reader.problem(format!("unsupported IRIS_TRANSPORT: {raw_transport}"));
            TransportKind::H3
        });
        let h3_ca_file = reader.string("IRIS_H3_CA_FILE", "");
        Self {
            base_url,
            transport,
            h3_ca_file: (!h3_ca_file.is_empty()).then(|| PathBuf::from(h3_ca_file)),
            h3_server_name: reader.string("IRIS_H3_SERVER_NAME", ""),
            bot_token: reader.secret("IRIS_BOT_TOKEN"),
            timeout: reader.seconds("IRIS_HTTP_TIMEOUT_SECONDS", Duration::from_secs(10)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = failed(&[(!self.bot_token.is_empty(), "IRIS_BOT_TOKEN is required")]);
        if self.base_url.is_empty() {
            problems.push("IRIS_BASE_URL is required".to_owned());
        } else if iris_client::parse_base_endpoint(&self.base_url).is_err() {
            problems.push("IRIS_BASE_URL must be a valid URL with a host".to_owned());
        }
        problems
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iris {
    pub webhook_token: Secret,
    pub client: IrisClient,
}

impl Iris {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            webhook_token: reader.secret("IRIS_WEBHOOK_TOKEN"),
            client: IrisClient::read(reader),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = failed(&[(
            !self.webhook_token.is_empty(),
            "IRIS_WEBHOOK_TOKEN is required",
        )]);
        problems.extend(self.client.problems());
        problems
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageQuota {
    pub daily: u64,
    pub disabled: bool,
    pub exempt_room_ids: Vec<String>,
    pub exempt_user_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub provider: ImageProvider,
    pub generation_model: String,
    pub edit_model: String,
    pub size: String,
    pub aspect_ratio: String,
    pub thinking_level: String,
    pub quality: String,
    pub moderation: String,
    pub grounding_timeout: Duration,
    pub grounding_header_timeout: Duration,
    pub quota: ImageQuota,
    pub vision_model: Option<String>,
    pub vision_timeout: Duration,
    pub vision_min_budget: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageThinkingLevel {
    Minimal,
    #[default]
    Medium,
    High,
}

impl ImageThinkingLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match chatbot_platform::plaintext::lower(value.trim()).as_str() {
            "minimal" => Some(Self::Minimal),
            "" | "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "MINIMAL",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
        }
    }
}

impl Image {
    pub fn generation_thinking_level(&self) -> Option<ImageThinkingLevel> {
        match self.provider {
            ImageProvider::OpenAi => Some(ImageThinkingLevel::default()),
            ImageProvider::Gemini | ImageProvider::Vertex => {
                ImageThinkingLevel::parse(&self.thinking_level)
            }
        }
    }
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let provider = read_image_provider(reader);
        let (generation_model, edit_model) = read_image_models(reader, provider);
        let size = read_image_size(reader, provider);
        let vision_model = reader.string("IMAGE_VISION_MODEL", "");
        Self {
            provider,
            generation_model,
            edit_model,
            size,
            aspect_ratio: reader.string("IMAGE_GENERATION_ASPECT_RATIO", ""),
            thinking_level: reader.lowercase(
                "IMAGE_GENERATION_THINKING_LEVEL",
                DEFAULT_IMAGE_THINKING_LEVEL,
            ),
            quality: reader.lowercase("IMAGE_GENERATION_QUALITY", DEFAULT_IMAGE_GENERATION_QUALITY),
            moderation: reader.string(
                "IMAGE_GENERATION_MODERATION",
                DEFAULT_IMAGE_GENERATION_MODERATION,
            ),
            grounding_timeout: reader.duration(
                "IMAGE_GENERATION_GROUNDING_TIMEOUT",
                Duration::from_mins(10),
            ),
            grounding_header_timeout: reader.duration(
                "IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT",
                Duration::from_mins(10),
            ),
            quota: ImageQuota {
                exempt_room_ids: reader.list("IMAGE_QUOTA_EXEMPT_ROOM_IDS"),
                exempt_user_ids: reader.list("IMAGE_QUOTA_EXEMPT_USER_IDS"),
                daily: reader.count("IMAGE_QUOTA_DAILY", 0),
                disabled: reader.flag("IMAGE_QUOTA_DISABLED", false),
            },
            vision_model: (!vision_model.is_empty()).then_some(vision_model),
            vision_timeout: reader.duration("IMAGE_VISION_TIMEOUT", Duration::from_secs(90)),
            vision_min_budget: reader.duration("IMAGE_VISION_MIN_BUDGET", Duration::from_secs(30)),
        }
    }

    pub(super) fn problems(&self, draw: &Draw, chat: &Chat) -> Vec<String> {
        if !draw.enabled {
            return Vec::new();
        }
        let mut problems = failed(&[(
            self.quota.daily > 0 || self.quota.disabled,
            "IMAGE_QUOTA_DAILY must be > 0 when image generation is enabled (set IMAGE_QUOTA_DISABLED=true to opt out for dev)",
        )]);
        match self.provider {
            ImageProvider::OpenAi => problems.extend(self.openai_problems(draw)),
            ImageProvider::Gemini => {
                problems.extend(self.gemini_common_problems());
                if chat.provider != ChatProvider::Gemini && chat.gemini.api_key.is_empty() {
                    problems.push(
                        "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required when IMAGE_PROVIDER=gemini"
                            .to_owned(),
                    );
                }
            }
            ImageProvider::Vertex => {
                problems.extend(self.gemini_common_problems());
                if chat.provider != ChatProvider::Vertex {
                    problems.extend(failed(&[
                        (
                            !chat.vertex.project.is_empty(),
                            "GOOGLE_CLOUD_PROJECT is required when IMAGE_PROVIDER=vertex",
                        ),
                        (
                            !chat.vertex.location.is_empty(),
                            "GOOGLE_CLOUD_LOCATION is required when IMAGE_PROVIDER=vertex",
                        ),
                        (
                            matches!(chat.vertex.location.as_str(), "" | "global"),
                            "GOOGLE_CLOUD_LOCATION must be global when IMAGE_PROVIDER=vertex",
                        ),
                    ]));
                }
            }
        }
        problems
    }

    fn openai_problems(&self, draw: &Draw) -> Vec<String> {
        let mut problems = failed(&[
            (
                !is_gemini_or_claude_model(&self.generation_model),
                "IMAGE_GENERATION_MODEL must not be a gemini-* or claude-* model when IMAGE_PROVIDER=openai",
            ),
            (
                !is_gemini_or_claude_model(&self.edit_model),
                "IMAGE_EDIT_MODEL must not be a gemini-* or claude-* model when IMAGE_PROVIDER=openai",
            ),
            (
                valid_image_size(&self.size),
                "IMAGE_GENERATION_SIZE must be auto or WxH with 16px-aligned sides, max side <= 3840, ratio <= 3:1, and 655360-8294400 total pixels",
            ),
            (
                matches!(self.quality.as_str(), "low" | "medium" | "high" | "auto"),
                "IMAGE_GENERATION_QUALITY must be low, medium, high, or auto",
            ),
            (
                matches!(self.moderation.as_str(), "low" | "auto"),
                "IMAGE_GENERATION_MODERATION must be low or auto",
            ),
        ]);
        problems.extend(non_zero(&[
            ("IMAGE_GENERATION_GROUNDING_TIMEOUT", self.grounding_timeout),
            (
                "IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT",
                self.grounding_header_timeout,
            ),
        ]));
        problems.extend(failed(&[
            (
                self.grounding_header_timeout <= self.grounding_timeout,
                "IMAGE_GENERATION_GROUNDING_RESPONSE_HEADER_TIMEOUT must be <= IMAGE_GENERATION_GROUNDING_TIMEOUT",
            ),
            (
                self.grounding_timeout <= draw.pool.attempt_timeout,
                "IMAGE_GENERATION_GROUNDING_TIMEOUT must be <= draw.executor.attempt_timeout",
            ),
        ]));
        problems
    }

    fn gemini_common_problems(&self) -> Vec<String> {
        let is_custom = is_gemini_custom_size(&self.size);
        failed(&[
            (
                !self.generation_model.is_empty(),
                "IMAGE_GENERATION_MODEL is required when draw is enabled",
            ),
            (
                self.generation_model.is_empty() || is_gemini_model(&self.generation_model),
                "IMAGE_GENERATION_MODEL must be a gemini-* model when IMAGE_PROVIDER is gemini or vertex",
            ),
            (
                !self.edit_model.is_empty(),
                "IMAGE_EDIT_MODEL is required when draw is enabled",
            ),
            (
                self.edit_model.is_empty() || is_gemini_model(&self.edit_model),
                "IMAGE_EDIT_MODEL must be a gemini-* model when IMAGE_PROVIDER is gemini or vertex",
            ),
            (
                valid_gemini_image_size(&self.size),
                "IMAGE_GENERATION_SIZE must be 1K, 2K, 4K, 8K, or WxH with sides in 16..=4096, ratio <= 8:1, and 262144-4194304 total pixels",
            ),
            (
                self.aspect_ratio.is_empty() || valid_gemini_aspect_ratio(&self.aspect_ratio),
                "IMAGE_GENERATION_ASPECT_RATIO must be empty or one of 1:1, 1:4, 4:1, 1:8, 8:1, 2:3, 3:2, 3:4, 4:3, 4:5, 5:4, 9:16, 16:9, or 21:9",
            ),
            (
                !is_custom || self.aspect_ratio.is_empty(),
                "IMAGE_GENERATION_ASPECT_RATIO cannot be combined with custom WxH IMAGE_GENERATION_SIZE",
            ),
            (
                self.generation_thinking_level().is_some(),
                "IMAGE_GENERATION_THINKING_LEVEL must be minimal, medium, or high",
            ),
        ])
    }

    pub(super) fn timeout_problems(&self) -> Vec<String> {
        non_zero(&[
            ("IMAGE_VISION_TIMEOUT", self.vision_timeout),
            ("IMAGE_VISION_MIN_BUDGET", self.vision_min_budget),
        ])
    }
}

fn read_image_provider(reader: &mut Reader<'_>) -> ImageProvider {
    let raw = reader.lowercase("IMAGE_PROVIDER", "gemini");
    ImageProvider::parse(&raw).unwrap_or_else(|| {
        reader.fail(
            "IMAGE_PROVIDER",
            "IMAGE_PROVIDER must be gemini, vertex, or openai",
        );
        ImageProvider::Gemini
    })
}

fn read_image_models(reader: &mut Reader<'_>, provider: ImageProvider) -> (String, String) {
    let default_generation = match provider {
        ImageProvider::Gemini | ImageProvider::Vertex => DEFAULT_GEMINI_IMAGE_MODEL,
        ImageProvider::OpenAi => DEFAULT_IMAGE_GENERATION_MODEL,
    };
    let generation = reader.string("IMAGE_GENERATION_MODEL", default_generation);
    let edit = match provider {
        ImageProvider::Gemini | ImageProvider::Vertex => {
            reader.string("IMAGE_EDIT_MODEL", &generation)
        }
        ImageProvider::OpenAi => reader.string("IMAGE_EDIT_MODEL", DEFAULT_IMAGE_EDIT_MODEL),
    };
    (generation, edit)
}

fn read_image_size(reader: &mut Reader<'_>, provider: ImageProvider) -> String {
    let default_size = match provider {
        ImageProvider::Gemini | ImageProvider::Vertex => DEFAULT_GEMINI_IMAGE_SIZE,
        ImageProvider::OpenAi => DEFAULT_IMAGE_GENERATION_SIZE,
    };
    let raw = reader.string("IMAGE_GENERATION_SIZE", default_size);
    match provider {
        ImageProvider::Gemini | ImageProvider::Vertex => normalize_gemini_size(&raw),
        ImageProvider::OpenAi => raw,
    }
}

fn normalize_gemini_size(raw: &str) -> String {
    let trimmed = raw.trim();
    match chatbot_platform::plaintext::lower(trimmed).as_str() {
        "1k" => "1K".to_owned(),
        "2k" => "2K".to_owned(),
        "4k" => "4K".to_owned(),
        "8k" => "8K".to_owned(),
        _ => trimmed.to_owned(),
    }
}

const GEMINI_ASPECT_RATIOS: [&str; 14] = [
    "1:1", "1:4", "4:1", "1:8", "8:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9",
    "21:9",
];

fn parse_dimensions(size: &str) -> Option<(u64, u64)> {
    let (width, height) = size.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn is_gemini_custom_size(size: &str) -> bool {
    let Some((width, height)) = parse_dimensions(size) else {
        return false;
    };
    let (long, short) = (width.max(height), width.min(height));
    short >= GEMINI_CUSTOM_MIN_SIDE
        && long <= GEMINI_CUSTOM_MAX_SIDE
        && long <= short.saturating_mul(GEMINI_CUSTOM_MAX_RATIO)
        && width.checked_mul(height).is_some_and(|pixels| {
            (GEMINI_CUSTOM_MIN_PIXELS..=GEMINI_CUSTOM_MAX_PIXELS).contains(&pixels)
        })
}

fn is_gemini_model(model: &str) -> bool {
    chatbot_platform::plaintext::lower(model.trim()).starts_with("gemini-")
}

fn is_gemini_or_claude_model(model: &str) -> bool {
    is_gemini_model(model) || crate::ai::is_claude_family(model)
}

fn valid_gemini_image_size(size: &str) -> bool {
    matches!(size, "1K" | "2K" | "4K" | "8K") || is_gemini_custom_size(size)
}

fn valid_gemini_aspect_ratio(ratio: &str) -> bool {
    GEMINI_ASPECT_RATIOS.contains(&ratio)
}

fn valid_image_size(size: &str) -> bool {
    if size == "auto" {
        return true;
    }
    let Some((width, height)) = parse_dimensions(size) else {
        return false;
    };
    let (long, short) = (width.max(height), width.min(height));
    short > 0
        && width.is_multiple_of(16)
        && height.is_multiple_of(16)
        && long <= IMAGE_MAX_SIDE
        && long <= short * IMAGE_MAX_RATIO
        && (IMAGE_MIN_PIXELS..=IMAGE_MAX_PIXELS).contains(&(width * height))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiUsage {
    pub retention_days: u64,
    pub question_status_lookup_timeout: Duration,
    pub write_timeout: Duration,
    pub prune_timeout: Duration,
}

impl AiUsage {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            retention_days: reader.count("AI_USAGE_RETENTION_DAYS", 30),
            question_status_lookup_timeout: reader
                .duration("QUESTION_STATUS_LOOKUP_TIMEOUT", Duration::from_secs(2)),
            write_timeout: reader.duration("AI_USAGE_WRITE_TIMEOUT", Duration::from_secs(2)),
            prune_timeout: reader.duration("AI_USAGE_PRUNE_TIMEOUT", Duration::from_secs(5)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = failed(&[(
            self.retention_days >= 7,
            "AI_USAGE_RETENTION_DAYS must be >= 7 to cover the durable inbox retry/idempotency horizon",
        )]);
        problems.extend(non_zero(&[
            (
                "QUESTION_STATUS_LOOKUP_TIMEOUT",
                self.question_status_lookup_timeout,
            ),
            ("AI_USAGE_WRITE_TIMEOUT", self.write_timeout),
            ("AI_USAGE_PRUNE_TIMEOUT", self.prune_timeout),
        ]));
        problems
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnthropicSearch {
    pub base_url: String,
    pub api_key: Secret,
    pub model: String,
    pub max_uses: u64,
    pub grounding_timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebSearch {
    Disabled,
    Native,
    AnthropicMessages(AnthropicSearch),
}

impl WebSearch {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let mode = reader.lowercase("WEB_SEARCH_MODE", "native");
        let search = AnthropicSearch {
            base_url: reader.string("WEB_SEARCH_ANTHROPIC_BASE_URL", ""),
            api_key: reader.secret("WEB_SEARCH_ANTHROPIC_API_KEY"),
            model: reader.string("WEB_SEARCH_ANTHROPIC_MODEL", ""),
            max_uses: reader.count("WEB_SEARCH_ANTHROPIC_MAX_USES", 3),
            grounding_timeout: reader
                .duration("WEB_SEARCH_GROUNDING_TIMEOUT", Duration::from_secs(30)),
        };
        match mode.as_str() {
            "disabled" => Self::Disabled,
            "native" => Self::Native,
            "anthropic_messages" => Self::AnthropicMessages(search),
            _ => {
                reader.problem("WEB_SEARCH_MODE must be disabled, native, or anthropic_messages");
                Self::Disabled
            }
        }
    }

    pub const fn grounding_budget(&self) -> Duration {
        match self {
            Self::AnthropicMessages(search) => search.grounding_timeout,
            Self::Disabled | Self::Native => Duration::ZERO,
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        match self {
            Self::Disabled | Self::Native => Vec::new(),
            Self::AnthropicMessages(search) => search.problems(),
        }
    }
}

impl AnthropicSearch {
    fn problems(&self) -> Vec<String> {
        let mut problems = failed(&[
            (
                !self.base_url.is_empty(),
                "WEB_SEARCH_ANTHROPIC_BASE_URL is required when WEB_SEARCH_MODE=anthropic_messages",
            ),
            (
                self.base_url.is_empty() || weburl::http_endpoint(&self.base_url).is_ok(),
                "WEB_SEARCH_ANTHROPIC_BASE_URL must be a valid http(s) URL",
            ),
            (
                !self.api_key.is_empty(),
                "WEB_SEARCH_ANTHROPIC_API_KEY or WEB_SEARCH_ANTHROPIC_API_KEY_FILE is required when WEB_SEARCH_MODE=anthropic_messages",
            ),
            (
                !self.model.is_empty(),
                "WEB_SEARCH_ANTHROPIC_MODEL is required when WEB_SEARCH_MODE=anthropic_messages",
            ),
            (
                !self.grounding_timeout.is_zero(),
                "WEB_SEARCH_GROUNDING_TIMEOUT must be > 0 when WEB_SEARCH_MODE=anthropic_messages",
            ),
        ]);
        problems.extend(at_least_one(&[(
            "WEB_SEARCH_ANTHROPIC_MAX_USES",
            self.max_uses,
        )]));
        problems
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TossInvest {
    pub client_id: Secret,
    pub client_secret: Secret,
}

impl TossInvest {
    pub(super) fn read(reader: &mut Reader<'_>) -> Option<Self> {
        let enabled = reader.flag("TOSSINVEST_ENABLED", false);
        let credentials = Self {
            client_id: reader.secret("TOSSINVEST_CLIENT_ID"),
            client_secret: reader.secret("TOSSINVEST_CLIENT_SECRET"),
        };
        enabled.then_some(credentials)
    }

    pub(super) fn problems(&self) -> Vec<String> {
        failed(&[
            (
                !self.client_id.is_empty(),
                "TOSSINVEST_CLIENT_ID or TOSSINVEST_CLIENT_ID_FILE is required when TOSSINVEST_ENABLED=true",
            ),
            (
                !self.client_secret.is_empty(),
                "TOSSINVEST_CLIENT_SECRET or TOSSINVEST_CLIENT_SECRET_FILE is required when TOSSINVEST_ENABLED=true",
            ),
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub ttl: Duration,
    pub max_count: u64,
    pub max_pinned: u64,
    pub max_list_size: u64,
    pub append_timeout: Duration,
}

impl Session {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            ttl: reader.duration("SESSION_TTL", Duration::from_hours(24)),
            max_count: reader.count("SESSION_MAX_COUNT", 20),
            max_pinned: reader.count("SESSION_MAX_PINNED", 10),
            max_list_size: reader.count("SESSION_MAX_LIST_SIZE", 20),
            append_timeout: reader.duration("SESSION_APPEND_TIMEOUT", Duration::from_secs(3)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = failed(&[(
            self.ttl >= Duration::from_secs(1),
            "SESSION_TTL must be >= 1s",
        )]);
        problems.extend(non_zero(&[("SESSION_APPEND_TIMEOUT", self.append_timeout)]));
        problems.extend(at_least_one(&[
            ("SESSION_MAX_COUNT", self.max_count),
            ("SESSION_MAX_PINNED", self.max_pinned),
            ("SESSION_MAX_LIST_SIZE", self.max_list_size),
        ]));
        problems
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hangang {
    pub comments_path: PathBuf,
    pub api_url: String,
    pub api_timeout: Duration,
}

impl Hangang {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            comments_path: reader.path("HANGANG_COMMENTS_PATH", "configs/hangang_comments.ko.yml"),
            api_url: reader.string("HANGANG_API_URL", "https://api.hangang.life/"),
            api_timeout: reader.duration("HANGANG_API_TIMEOUT", Duration::from_secs(5)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        non_zero(&[("HANGANG_API_TIMEOUT", self.api_timeout)])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionInbox {
    pub enabled: bool,
    pub disabled_room_ids: Vec<String>,
    pub disabled_user_ids: Vec<String>,
    pub recent_window: Duration,
    pub retention: Duration,
    pub prune_interval: Duration,
    pub prune_batch_size: u64,
}

impl MentionInbox {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let enabled = reader.flag("MENTION_INBOX_ENABLED", true);
        let recent_window = reader
            .signed_duration("MENTION_INBOX_RECENT_WINDOW", Duration::from_mins(10))
            .unwrap_or(0);
        if enabled && recent_window < 0 {
            reader
                .problem("MENTION_INBOX_RECENT_WINDOW must be >= 0 when mention inbox is enabled");
        }
        Self {
            enabled,
            disabled_room_ids: id_list(reader, "MENTION_INBOX_DISABLED_ROOM_IDS"),
            disabled_user_ids: id_list(reader, "MENTION_INBOX_DISABLED_USER_IDS"),
            recent_window: u64::try_from(recent_window)
                .map_or(Duration::ZERO, Duration::from_nanos),
            retention: reader.duration("MENTION_INBOX_RETENTION", Duration::from_hours(720)),
            prune_interval: reader
                .duration("MENTION_INBOX_PRUNE_INTERVAL", Duration::from_hours(24)),
            prune_batch_size: reader.count("MENTION_INBOX_PRUNE_BATCH_SIZE", 500),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = id_problems(
            "MENTION_INBOX_DISABLED_ROOM_IDS",
            &self.disabled_room_ids,
            i64::MAX.unsigned_abs(),
        );
        problems.extend(id_problems(
            "MENTION_INBOX_DISABLED_USER_IDS",
            &self.disabled_user_ids,
            u64::MAX,
        ));
        problems.extend(non_zero(&[
            ("MENTION_INBOX_RETENTION", self.retention),
            ("MENTION_INBOX_PRUNE_INTERVAL", self.prune_interval),
        ]));
        problems.extend(failed(&[
            (
                (1..=10_000).contains(&self.prune_batch_size),
                "MENTION_INBOX_PRUNE_BATCH_SIZE must be between 1 and 10000",
            ),
            (
                !self.enabled || self.retention.is_zero() || self.retention >= self.recent_window,
                "MENTION_INBOX_RETENTION must be at least MENTION_INBOX_RECENT_WINDOW when mention inbox is enabled",
            ),
        ]));
        problems
    }
}

fn id_list(reader: &mut Reader<'_>, key: &str) -> Vec<String> {
    let raw = reader.secret(key);
    let raw = raw.expose().trim();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(',').map(|part| part.trim().to_owned()).collect()
}

fn id_problems(key: &str, ids: &[String], maximum: u64) -> Vec<String> {
    let (mut blank_or_duplicate, mut non_canonical) = (false, false);
    let mut seen: Vec<&str> = Vec::new();
    for id in ids.iter().map(|id| id.trim()) {
        let canonical = id
            .parse::<u64>()
            .is_ok_and(|value| value != 0 && value <= maximum && value.to_string() == id);
        if id.is_empty() || (canonical && seen.contains(&id)) {
            blank_or_duplicate = true;
        } else if !canonical {
            non_canonical = true;
        } else {
            seen.push(id);
        }
    }
    let mut problems = Vec::new();
    if blank_or_duplicate {
        problems.push(format!("{key} must not contain blank or duplicate entries"));
    }
    if non_canonical {
        problems.push(format!("{key} must contain canonical positive decimal IDs"));
    }
    problems
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamNotify {
    pub first_delay: Duration,
    pub second_delay: Duration,
}

impl StreamNotify {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            first_delay: reader.duration("STREAM_NOTIFY_FIRST_DELAY", Duration::from_secs(10)),
            second_delay: reader.duration("STREAM_NOTIFY_SECOND_DELAY", Duration::from_secs(40)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = non_zero(&[
            ("STREAM_NOTIFY_FIRST_DELAY", self.first_delay),
            ("STREAM_NOTIFY_SECOND_DELAY", self.second_delay),
        ]);
        problems.extend(failed(&[(
            self.first_delay.is_zero()
                || self.second_delay.is_zero()
                || self.second_delay > self.first_delay,
            "STREAM_NOTIFY_SECOND_DELAY must be greater than STREAM_NOTIFY_FIRST_DELAY",
        )]));
        problems
    }
}
