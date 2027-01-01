use std::io::Write;
use std::path::PathBuf;

use tokio_util::sync::CancellationToken;

use super::environment::Environment;
use super::flags::{FlagSet, Parsed, Spec};
use super::report;
use super::serve::Logging;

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
