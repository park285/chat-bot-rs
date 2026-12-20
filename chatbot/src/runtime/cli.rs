use std::io::Write;
use std::path::PathBuf;

use chatbot_platform::errorchain::Chain;
use chatbot_provider::config::Config;
use chatbot_state::storage::statedb::{self, StateDb};
use tokio_util::sync::CancellationToken;

use super::assembly::Assembly;
use super::environment::{Environment, Loaded};
use super::flags::{FlagSet, Kind, Parsed, Rejection, Spec};
use super::providers::{self, Endpoints};
use super::serve::{self, Failure, Logging};
use super::{backup, clients, emoticon_sync, probe, report, resolve};

const DEFAULT_PROGRAM: &str = "chat-bot";
const CHECK_WORKER_PROFILE: &str = "check-worker-profile";
const CHECK_AI_PROVIDERS: &str = "check-ai-providers";
const FRESH_INSTALL: &str = "fresh-install";
const FRESH_INSTALL_REJECTED: &str = "fresh install configuration rejected";

pub(super) const FLAGS: &[Spec] = &[
    Spec {
        name: CHECK_WORKER_PROFILE,
        kind: Kind::Switch,
        usage: "로컬 Stack Worker Profile을 실제 부팅 경로와 동일하게 검증하고 종료",
    },
    Spec {
        name: CHECK_AI_PROVIDERS,
        kind: Kind::Switch,
        usage: "실제 부팅 설정과 필요한 AI 공급자의 인증 준비 상태를 검증하고 종료",
    },
    Spec {
        name: FRESH_INSTALL,
        kind: Kind::Switch,
        usage: "빈 상태 DB에 fresh 원장을 기록하고 종료",
    },
];

pub struct Invocation<'a> {
    pub args: Vec<String>,
    pub environment: Environment,
    pub stdout: &'a mut (dyn Write + Send),
    pub stderr: &'a mut (dyn Write + Send),
    pub shutdown: CancellationToken,
    pub logging: Logging,
}

impl Invocation<'_> {
    pub(super) fn subcommand(
        &mut self,
        name: &str,
        specs: &'static [Spec],
        args: &[String],
    ) -> Option<Parsed> {
        let set = FlagSet { name, specs };
        let message = match set.parse(args) {
            Ok(parsed) if parsed.rest.is_empty() => return Some(parsed),
            Ok(_) => set.usage(),
            Err(rejection) => set.report(&rejection),
        };
        let _ = self.stderr.write_all(message.as_bytes());
        None
    }

    pub(super) fn write_report(&mut self, stage: &str, bytes: &[u8], on_success: u8) -> u8 {
        if let Err(error) = self
            .stdout
            .write_all(bytes)
            .and_then(|()| self.stdout.flush())
        {
            report::stage(self.stderr, stage, &error);
            return 1;
        }
        on_success
    }

    pub(super) fn state_path(&self) -> PathBuf {
        self.environment
            .plain()
            .path("STATE_DB_PATH")
            .unwrap_or_default()
    }
}

pub(super) async fn finish_state<R: sqlitedb::Role, T>(
    db: StateDb<R>,
    outcome: Result<T, String>,
) -> Result<T, String> {
    let closed = db.close().await.map_err(|error| Chain(&error).to_string());
    match (outcome, closed) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(format!(
            "operation completed, close state database: {error}"
        )),
        (Err(first), Err(second)) => Err(format!("{first}\nclose state database: {second}")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Serve,
    Check { providers: bool },
    FreshInstall,
}

impl Mode {
    pub(super) fn from_flags(parsed: &Parsed) -> Option<Self> {
        let profile = parsed.switch(CHECK_WORKER_PROFILE);
        let providers = parsed.switch(CHECK_AI_PROVIDERS);
        let fresh = parsed.switch(FRESH_INSTALL);
        match (profile || providers, fresh) {
            _ if !parsed.rest.is_empty() => None,
            (true, true) => None,
            (true, false) => Some(Self::Check { providers }),
            (false, true) => Some(Self::FreshInstall),
            (false, false) => Some(Self::Serve),
        }
    }
}

pub async fn execute<A: Assembly>(mut invocation: Invocation<'_>, assembly: A) -> u8 {
    let args = std::mem::take(&mut invocation.args);
    let program = args.first().map_or(DEFAULT_PROGRAM, String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    if let Some(code) = dispatch_subcommand(rest, &mut invocation).await {
        return code;
    }
    Box::pin(main_command(program, rest, &mut invocation, assembly)).await
}

async fn dispatch_subcommand(rest: &[String], invocation: &mut Invocation<'_>) -> Option<u8> {
    let (command, tail) = rest.split_first()?;
    match command.as_str() {
        "templates" => Some(Box::pin(super::templates::run(tail, invocation)).await),
        backup::COMMAND => Some(Box::pin(backup::run(tail, invocation)).await),
        resolve::COMMAND => Some(Box::pin(resolve::run(tail, invocation)).await),
        probe::COMMAND => Some(Box::pin(probe::run(tail, invocation)).await),
        emoticon_sync::COMMAND => Some(Box::pin(emoticon_sync::run(tail, invocation)).await),
        _ => None,
    }
}

async fn main_command<A: Assembly>(
    program: &str,
    args: &[String],
    invocation: &mut Invocation<'_>,
    assembly: A,
) -> u8 {
    let set = FlagSet {
        name: program,
        specs: FLAGS,
    };
    let mode = match set.parse(args) {
        Ok(parsed) => Mode::from_flags(&parsed),
        Err(rejection) => {
            let written = invocation
                .stderr
                .write_all(set.report(&rejection).as_bytes())
                .and_then(|()| invocation.stderr.flush());
            return if rejection == Rejection::Help {
                u8::from(written.is_err())
            } else {
                2
            };
        }
    };
    let Some(mode) = mode else {
        let _ = invocation.stderr.write_all(set.usage().as_bytes());
        return 2;
    };
    let loaded = match invocation.environment.load() {
        Ok(loaded) => loaded,
        Err(error) => {
            let error = if mode == Mode::FreshInstall {
                FRESH_INSTALL_REJECTED.to_owned()
            } else {
                Chain(&error).to_string()
            };
            report::stage_text(invocation.stderr, "load config", &error);
            return 1;
        }
    };
    match mode {
        Mode::Check { providers } => {
            let endpoints = providers.then_some(providers::PRODUCTION);
            check(&loaded, endpoints.as_ref(), invocation).await
        }
        Mode::FreshInstall => fresh_install(&loaded.config, invocation).await,
        Mode::Serve => serve(loaded, invocation, assembly).await,
    }
}

async fn serve<A: Assembly>(loaded: Loaded, invocation: &mut Invocation<'_>, assembly: A) -> u8 {
    let shutdown = invocation.shutdown.clone();
    match serve::run(loaded, invocation.logging, shutdown, assembly).await {
        Ok(()) => 0,
        Err(Failure::Build(error)) => {
            report::stage(invocation.stderr, "build app", &error);
            1
        }
        Err(Failure::Run(error)) => {
            report::failure(
                invocation.stderr,
                report::RUN_FAILED,
                &Chain(&error).to_string(),
            );
            1
        }
    }
}

pub(super) async fn check(
    loaded: &Loaded,
    endpoints: Option<&Endpoints<'_>>,
    invocation: &mut Invocation<'_>,
) -> u8 {
    let config = &loaded.config;
    if let Some(endpoints) = endpoints {
        let checked = match providers::client() {
            Ok(client) => {
                let credentials = loaded
                    .env
                    .var_os(clients::CREDENTIALS_ENV)
                    .map(PathBuf::from);
                providers::check(config, &client, endpoints, credentials).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = checked {
            report::failure(invocation.stderr, report::PROVIDER_CHECK_FAILED, &error);
            return 1;
        }
    }
    let summary = config.workers.profile.identity_summary();
    match serde_json::to_vec_pretty(&summary) {
        Ok(mut encoded) => {
            encoded.push(b'\n');
            invocation.write_report("write worker profile", &encoded, 0)
        }
        Err(error) => {
            report::stage(invocation.stderr, "encode worker profile", &error);
            1
        }
    }
}

async fn fresh_install(config: &Config, invocation: &mut Invocation<'_>) -> u8 {
    if let Err(error) = chatbot_session::messages::database_path(&config.state_db_path) {
        report::stage(invocation.stderr, "validate state database path", &error);
        return 1;
    }
    let db = match statedb::open(config.state_db_path.clone()).await {
        Ok(db) => db,
        Err(error) => {
            report::stage(invocation.stderr, "open state database", &error);
            return 1;
        }
    };
    let recorded = statedb::record_fresh_origin(&db)
        .await
        .map_err(|error| Chain(&error).to_string());
    match finish_state(db, recorded).await {
        Ok(()) => 0,
        Err(error) => {
            report::stage_text(invocation.stderr, "record fresh state origin", &error);
            1
        }
    }
}
