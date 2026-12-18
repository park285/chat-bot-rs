use chatbot_platform::errorchain::Chain;
use chatbot_provider::config::{self, Config, DOTENV_ENABLE_KEY, DOTENV_PATH_KEY};
use envutil::{DotenvOptions, Env};

#[derive(Clone)]
pub enum Environment {
    Process,
    Fixed(Env),
}

pub(super) struct Loaded {
    pub config: Config,
    pub env: Env,
}

impl Environment {
    pub(super) fn plain(&self) -> Env {
        match self {
            Self::Process => Env::from_process(),
            Self::Fixed(env) => env.clone(),
        }
    }

    pub(super) fn load(&self) -> Result<Loaded, config::Error> {
        let env = match self {
            Self::Process => Env::load(
                None,
                DotenvOptions {
                    enable_key: Some(DOTENV_ENABLE_KEY),
                    path_key: Some(DOTENV_PATH_KEY),
                },
            )
            .map_err(|error| {
                config::Error::Load(vec![format!(
                    "load local dotenv: {error}",
                    error = Chain(&error)
                )])
            })?,
            Self::Fixed(env) => env.clone(),
        };
        let profile = Config::load_profile(&env)?;
        let config = Config::load(&env, &profile)?;
        Ok(Loaded { config, env })
    }
}
