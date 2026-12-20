use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use chatbot_provider::config::{self, Config};
use envutil::Env;
use tempfile::TempDir;
use workercontract::PROFILE_FILE_ENV;

use tokio_util::sync::CancellationToken;

use super::super::{Assembly, Environment, Invocation, Logging, Production, execute};

const PROFILE: &str =
    include_str!("../../../../crates/provider/src/config/testdata/stack-worker-profile.json");

pub struct Fixture {
    pub vars: BTreeMap<String, String>,
    pub directory: TempDir,
}

fn assets(path: &str) -> String {
    format!("{}/../configs/{path}", env!("CARGO_MANIFEST_DIR"))
}

impl Fixture {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().expect("create fixture directory");
        let state = directory.path().join("state");
        fs::create_dir(&state).expect("create state directory");
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).expect("restrict state");
        let mut fixture = Self {
            vars: BTreeMap::new(),
            directory,
        };
        let profile = fixture.file("profile.json", PROFILE);
        let state_db = fixture.state_db_path();
        for (key, value) in [
            ("IRIS_BASE_URL", "https://iris.example"),
            ("IRIS_WEBHOOK_TOKEN", "fixture-webhook-token"),
            ("IRIS_BOT_TOKEN", "fixture-bot-token"),
            ("OPENAI_API_KEY", "fixture-openai-key"),
            ("GEMINI_API_KEY", "fixture-gemini-key"),
            ("IMAGE_QUOTA_DAILY", "9"),
            ("VALKEY_URL", "redis://127.0.0.1:6379/1"),
            (
                "CHATBOTRS_H3_CERT_FILE",
                "/run/chatbotrs/certs/chatbotrs-h3.crt",
            ),
            (
                "CHATBOTRS_H3_KEY_FILE",
                "/run/chatbotrs/certs/chatbotrs-h3.key",
            ),
            ("MESSAGES_PATH", &assets("messages.ko.yml")),
            ("PROMPTS_PATH", &assets("prompts.ko.yml")),
            ("PERSONAS_PATH", &assets("personas.yml")),
            ("SKILLS_DIR", &assets("skills")),
            ("HANGANG_COMMENTS_PATH", &assets("hangang_comments.ko.yml")),
            ("RESPONSE_SCHEMA_DIR", &assets("schemas")),
            ("UI_LABELS_PATH", &assets("ui_labels.yml")),
            ("RESPONSE_RENDERER_PATH", &assets("response_renderer.yml")),
            (PROFILE_FILE_ENV, &profile),
            ("STATE_DB_PATH", &state_db),
        ] {
            fixture.set(key, value);
        }
        fixture
    }

    pub fn set(&mut self, key: &str, value: &str) -> &mut Self {
        self.vars.insert(key.to_owned(), value.to_owned());
        self
    }

    pub fn file(&self, name: &str, content: &str) -> String {
        let path = self.directory.path().join(name);
        fs::write(&path, content).expect("write fixture file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("restrict file");
        path.to_str().expect("utf-8 path").to_owned()
    }

    pub async fn init_messages(&self) {
        let config = self.load().expect("config");
        chatbot_session::messages::install(
            &config.state_db_path.with_file_name("templates.db"),
            &config.assets.messages,
        )
        .await
        .expect("install messages");
    }

    pub fn state_db_path(&self) -> String {
        self.directory
            .path()
            .join("state")
            .join("chatbot.db")
            .to_str()
            .expect("utf-8 path")
            .to_owned()
    }

    pub fn env(&self) -> Env {
        Env::from_pairs(self.vars.clone())
    }

    pub fn load(&self) -> Result<Config, config::Error> {
        let env = self.env();
        Config::load(&env, &Config::load_profile(&env)?)
    }
}

pub struct Outcome {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

pub async fn run<A: Assembly>(
    env: Env,
    args: &[&str],
    assembly: A,
    shutdown: CancellationToken,
) -> Outcome {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let invocation = Invocation {
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        environment: Environment::Fixed(env),
        stdout: &mut stdout,
        stderr: &mut stderr,
        shutdown,
        logging: Logging::Inherit,
    };
    let code = execute(invocation, assembly).await;
    Outcome {
        code,
        stdout: String::from_utf8(stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(stderr).expect("utf-8 stderr"),
    }
}

pub async fn command(env: Env, args: &[&str]) -> Outcome {
    run(env, args, Production, CancellationToken::new()).await
}
