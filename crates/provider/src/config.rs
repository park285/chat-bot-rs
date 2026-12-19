mod access;
mod ai;
mod reader;
mod runtime;
mod shared;
#[cfg(test)]
mod tests;
mod workers;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use envutil::Env;
use workercontract::LoadedProfile;
use zeroize::Zeroizing;

pub use self::access::{Access, Admin, AdminRole};
pub use self::ai::{Ai, Anthropic, Breaker, Chat, ChatProvider, Gemini, Vertex};
use self::reader::Reader;
pub use self::runtime::{
    AiUsage, AnthropicSearch, H3Server, Hangang, Image, ImageProvider, ImageQuota,
    ImageThinkingLevel, Iris, IrisClient, MentionInbox, Session, StreamNotify, TossInvest,
    WebSearch,
};
pub use self::shared::{
    Assets, Guard, GuardEscalation, HttpTimeouts, Listener, Metrics, Ready, Valkey,
};
pub use self::workers::{Command, Draw, Inbox, Pool, SUMMARY, Workers, identity};

use chatbot_platform::errorchain::Chain;

pub const DEFAULT_CHAT_MODEL: &str = "gpt-5.6-terra";
pub const DEFAULT_VERTEX_CHAT_MODEL: &str = "gemini-4-neon";
pub const DOTENV_ENABLE_KEY: &str = "CHATBOTRS_LOAD_DOTENV";
pub const DOTENV_PATH_KEY: &str = "CHATBOTRS_DOTENV_PATH";

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub(crate) const fn from_zeroizing(value: Zeroizing<String>) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(if self.0.is_empty() {
            "Secret(empty)"
        } else {
            "Secret(redacted)"
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("load bot config: {}", .0.join("; "))]
    Load(Vec<String>),
    #[error("validate loaded bot config: validate bot config: {}", .0.join("; "))]
    Invalid(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Config {
    pub log: logging::Config,
    pub metrics: Metrics,
    pub ready: Ready,
    pub admin: Admin,
    pub access: Access,
    pub valkey: Valkey,
    pub assets: Assets,
    pub guard: Guard,
    pub http: HttpTimeouts,
    pub h3: H3Server,
    pub iris: Iris,
    pub image: Image,
    pub ai_usage: AiUsage,
    pub chat: Chat,
    pub web_search: WebSearch,
    pub toss_invest: Option<TossInvest>,
    pub ai: Ai,
    pub session: Session,
    pub hangang: Hangang,
    pub mention_inbox: MentionInbox,
    pub stream: StreamNotify,
    pub state_db_path: PathBuf,
    pub workers: Workers,
}

impl Config {
    pub fn load(env: &Env, profile: &LoadedProfile) -> Result<Self, Error> {
        let workers = workers::load(profile).map_err(|failure| Error::Load(vec![failure]))?;
        let mut reader = Reader::new(env);
        let config = Self::read(&mut reader, workers);
        let mut problems = reader.finish().map_err(Error::Load)?;
        problems.extend(config.problems());
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(Error::Invalid(problems))
        }
    }

    pub fn load_profile(env: &Env) -> Result<LoadedProfile, Error> {
        workercontract::load_profile_from(identity(), env).map_err(|failure| {
            Error::Load(vec![format!(
                "load stack worker profile: {failure}",
                failure = Chain(&failure)
            )])
        })
    }

    fn read(reader: &mut Reader<'_>, workers: Workers) -> Self {
        let chat = Chat::read(reader);
        let ai = Ai::read(reader, chat.provider);
        Self {
            log: shared::read_log(reader),
            metrics: Metrics::read(reader),
            ready: Ready::read(reader),
            admin: Admin::read(reader),
            access: Access::read(reader),
            valkey: Valkey::read(reader),
            assets: Assets::read(reader),
            guard: Guard::read(reader),
            http: HttpTimeouts::read(reader),
            h3: H3Server::read(reader),
            iris: Iris::read(reader),
            image: Image::read(reader),
            ai_usage: AiUsage::read(reader),
            chat,
            web_search: WebSearch::read(reader),
            toss_invest: TossInvest::read(reader),
            ai,
            session: Session::read(reader),
            hangang: Hangang::read(reader),
            mention_inbox: MentionInbox::read(reader),
            stream: StreamNotify::read(reader),
            state_db_path: reader.path("STATE_DB_PATH", ""),
            workers,
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = self.ready.problems();
        problems.extend(self.http.problems());
        problems.extend(self.valkey.problems());
        problems.extend(self.guard.problems());
        problems.extend(self.admin.problems());
        problems.extend(self.state_db_problems());
        problems.extend(self.h3.problems());
        problems.extend(self.iris.problems());
        problems.extend(self.image.problems(&self.workers.draw, &self.chat));
        problems.extend(self.ai_usage.problems());
        problems.extend(self.chat.problems(&self.ai));
        problems.extend(
            self.chat
                .provider
                .model_family_problems(&self.ai, &self.image),
        );
        problems.extend(self.ai.problems(self.requires_openai_client()));
        problems.extend(self.image.timeout_problems());
        problems.extend(self.stream.problems());
        problems.extend(self.web_search.problems());
        problems.extend(self.toss_invest.iter().flat_map(TossInvest::problems));
        problems.extend(self.assets.problems());
        problems.extend(self.session.problems());
        problems.extend(self.hangang.problems());
        problems.extend(self.metrics.problems());
        problems.extend(self.command_budget_problems());
        problems.extend(self.mention_inbox.problems());
        problems
    }

    pub const fn requires_openai_client(&self) -> bool {
        matches!(self.chat.provider, ChatProvider::OpenAi)
            || (self.workers.draw.enabled && matches!(self.image.provider, ImageProvider::OpenAi))
    }

    pub const fn requires_vertex_credentials(&self) -> bool {
        matches!(self.chat.provider, ChatProvider::Vertex)
            || (self.workers.draw.enabled && matches!(self.image.provider, ImageProvider::Vertex))
    }

    fn state_db_problems(&self) -> Vec<String> {
        failed(&[(
            !self.state_db_path.as_os_str().is_empty(),
            "STATE_DB_PATH is required",
        )])
    }

    fn command_budget_problems(&self) -> Vec<String> {
        let command = &self.workers.command;
        let ask = chatbot_platform::workerbudget::validate_ask_timeout(
            command.ask_timeout,
            self.ai.stream_timeout,
            command.cleanup_timeout,
            self.web_search.grounding_budget(),
        );
        let image = chatbot_platform::workerbudget::validate_image_timeout(
            command.image_timeout,
            self.image.vision_timeout,
        );
        [
            ask.err().map(|error| Chain(&error).to_string()),
            image.err().map(|error| Chain(&error).to_string()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn failed(checks: &[(bool, &str)]) -> Vec<String> {
    checks
        .iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, message)| (*message).to_owned())
        .collect()
}

fn non_zero(durations: &[(&str, Duration)]) -> Vec<String> {
    durations
        .iter()
        .filter(|(_, value)| value.is_zero())
        .map(|(key, _)| format!("{key} must be > 0"))
        .collect()
}

fn at_least_one(values: &[(&str, u64)]) -> Vec<String> {
    values
        .iter()
        .filter(|(_, value)| *value < 1)
        .map(|(key, _)| format!("{key} must be >= 1"))
        .collect()
}
