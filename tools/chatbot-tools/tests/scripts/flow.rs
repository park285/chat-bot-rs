use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::fakes;
use crate::support::{
    Outcome, combined, exists, private_dir, quote_path, read_text, repo_root, temp_dir, write_file,
};

pub const OLD_IMAGE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
pub const NEW_IMAGE: &str = "2222222222222222222222222222222222222222222222222222222222222222";
pub const BOT_SERVICE: &str = "chatbotrs-bot.service";
pub const STATE_INIT: &str = "state-init --fresh-install";
pub const NO_BUILD: &str = "--no-build";
pub const FRESH_INSTALL: &str = "--fresh-install";

const SECRET_KEYS: [&str; 3] = ["OPENAI_API_KEY", "IRIS_BOT_TOKEN", "IRIS_WEBHOOK_TOKEN"];

fn canary(key: &str) -> String {
    format!(
        "{}-canary-{}",
        key.replace('_', "-").to_lowercase(),
        key.len()
    )
}

pub fn image(id: &str) -> String {
    format!("FAKE_BOT_ID={id}")
}

pub struct Flow {
    _dir: TempDir,
    pub root: PathBuf,
    pub fake_state: PathBuf,
    pub state_file: PathBuf,
    pub quadlet_dir: PathBuf,
    script: PathBuf,
    env: Vec<(String, String)>,
}

impl Flow {
    pub fn new() -> Self {
        let dir = temp_dir();
        let root = dir.path().canonicalize().expect("canonical temp dir");
        let secrets = root.join("stack-secrets");
        let fake = install_program(&root, &secrets);
        let state_dir = root.join("var/lib/chat-bot-rs");
        let flow = Self {
            script: root.join("scripts/chatbotrs-redeploy.sh"),
            fake_state: root.join("fake-state"),
            state_file: state_dir.join("quadlet.env"),
            quadlet_dir: root.join("etc/containers/systemd/chat-bot-rs"),
            env: Vec::new(),
            root,
            _dir: dir,
        };
        write_inputs(&flow.root, &secrets);
        write_common_env(&secrets.join("common.env"));
        flow.write_mcs_policies();
        let canaries: String = SECRET_KEYS.iter().map(|key| canary(key) + "\n").collect();
        write_file(&flow.fake_state.join("canaries"), &canaries, 0o600);
        let env = flow.base_env(&fake, &secrets, &state_dir);
        Self { env, ..flow }
    }

    fn base_env(&self, fake: &Path, secrets: &Path, state_dir: &Path) -> Vec<(String, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let display = |path: &Path| path.to_str().expect("UTF-8 path").to_owned();
        [
            ("PATH", format!("{}:{path}", display(fake))),
            ("HOME", display(&self.root)),
            ("TMPDIR", display(&self.root.join("tmp"))),
            (
                "CHATBOTRS_UID",
                rustix::process::getuid().as_raw().to_string(),
            ),
            (
                "CHATBOTRS_GID",
                rustix::process::getgid().as_raw().to_string(),
            ),
            (
                "CHATBOTRS_COMMON_ENV_FILE",
                display(&secrets.join("common.env")),
            ),
            ("CHATBOTRS_QUADLET_DIR", display(&self.quadlet_dir)),
            ("CHATBOTRS_STATE_DIR", display(state_dir)),
            (
                "CHATBOTRS_QUADLET_GENERATOR",
                display(&fake.join("quadlet")),
            ),
            ("FAKE_STATE", display(&self.fake_state)),
            ("FAKE_STATE_FILE", display(&self.state_file)),
            ("FAKE_QUADLET_DIR", display(&self.quadlet_dir)),
            ("FAKE_PLATFORM", "linux/arm64".to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    pub fn mcs_policy_dir(&self, unit: &str) -> PathBuf {
        self.quadlet_dir
            .parent()
            .expect("quadlet parent")
            .join(format!("{unit}.container.d"))
    }

    pub fn vault_gate_dropin(unit: &str) -> String {
        let gate = format!("iris-vault-gate@{unit}.service");
        format!(
            "[Unit]\nWants={gate}\nAfter={gate}\n\n[Service]\nExecCondition=+/bin/sh -c '/usr/bin/systemctl start --no-ask-password {gate} || exit 255'\n"
        )
    }

    pub fn vault_gate_dropin_path(&self, unit: &str) -> PathBuf {
        self.quadlet_dir
            .join(format!("{unit}.container.d/50-iris-vault-gate.conf"))
    }

    pub fn write_vault_gate_dropins(&self) {
        fs::create_dir_all(&self.quadlet_dir).expect("create quadlet dir");
        fs::set_permissions(
            &self.quadlet_dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .expect("chmod quadlet dir");
        for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
            let path = self.vault_gate_dropin_path(unit);
            let dir = path.parent().expect("dropin dir");
            write_file(&path, &Self::vault_gate_dropin(unit), 0o644);
            fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .expect("chmod gate dropin dir");
        }
    }

    fn write_mcs_policies(&self) {
        for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
            let dir = self.mcs_policy_dir(unit);
            write_file(
                &dir.join("50-mcs-level.conf"),
                "[Container]\nSecurityLabelLevel=s0:c902,c903\n",
                0o644,
            );
            fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .expect("chmod policy dir");
        }
    }

    pub fn fake_bin(&self, name: &str, content: &str) {
        write_file(&self.root.join("fake-bin").join(name), content, 0o700);
    }

    pub fn deploy(&self, env: &[&str]) -> Outcome {
        self.deploy_with(&[NO_BUILD], env)
    }

    pub fn deploy_with(&self, args: &[&str], env: &[&str]) -> Outcome {
        write_file(&self.fake_state.join("events"), "", 0o600);
        let mut command = Command::new("bash");
        command
            .process_group(0)
            .arg(&self.script)
            .args(args)
            .current_dir(&self.root)
            .env_clear();
        command.envs(
            self.env
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
        command.envs(
            env.iter()
                .map(|pair| pair.split_once('=').expect("KEY=value")),
        );
        combined(command)
    }

    pub fn must_deploy(&self, env: &[&str]) -> Vec<String> {
        if self.state_db_exists() {
            self.must_deploy_with(&[NO_BUILD], env)
        } else {
            self.must_deploy_with(&[NO_BUILD, FRESH_INSTALL], env)
        }
    }

    pub fn must_deploy_with(&self, args: &[&str], env: &[&str]) -> Vec<String> {
        let outcome = self.deploy_with(args, env);
        assert!(
            outcome.ok(),
            "redeploy failed: {}\nevents:\n{}",
            outcome.output,
            self.events().join("\n")
        );
        self.assert_no_secret_exposure(&outcome.output);
        self.events()
    }

    pub fn events(&self) -> Vec<String> {
        let events = read_text(&self.fake_state.join("events"));
        let trimmed = events.trim();
        if trimmed.is_empty() {
            return vec![String::new()];
        }
        trimmed.lines().map(str::to_owned).collect()
    }

    pub fn state(&self) -> String {
        read_text(&self.state_file)
    }

    pub fn state_dir(&self) -> &Path {
        self.state_file.parent().expect("state dir")
    }

    pub fn state_image(&self) -> String {
        self.state()
            .lines()
            .find_map(|line| line.strip_prefix("CHATBOTRS_IMAGE="))
            .unwrap_or_default()
            .to_owned()
    }

    pub fn state_db_path(&self) -> PathBuf {
        self.state_dir().join("state/chatbotrs-state.db")
    }

    pub fn state_db_exists(&self) -> bool {
        self.state_db_path().exists()
    }

    pub fn exists(&self, name: &str) -> bool {
        self.fake_state.join(name).exists()
    }

    pub fn assert_no_secret_exposure(&self, output: &str) {
        let events = self.events().join("\n");
        for key in SECRET_KEYS {
            let value = canary(key);
            assert!(
                !output.contains(&value) && !events.contains(&value),
                "{key} reached helper output or argv:\n{output}\n{events}"
            );
        }
        assert!(
            !events.contains("podman environment exposed a secret"),
            "{events}"
        );
    }
}

fn write_common_env(path: &Path) {
    let lines = format!(
        "TAILSCALE_BIND_IP=192.0.2.10\nIRIS_PEER_IPV4=192.0.2.20\nIMAGE_QUOTA_DAILY=10\nOPENAI_API_KEY={}\n",
        canary("OPENAI_API_KEY")
    );
    write_file(path, &lines, 0o600);
}

fn install_program(root: &Path, secrets: &Path) -> PathBuf {
    let repo = repo_root();
    for rel in [
        "deploy",
        "scripts/chatbotrs-redeploy.sh",
        "scripts/lib/chatbotrs-image-candidate.sh",
        "scripts/lib/chatbotrs-quadlet.sh",
        "scripts/lib/chatbotrs-state-origin.sh",
    ] {
        let link = root.join(rel);
        private_dir(link.parent().expect("link parent"));
        std::os::unix::fs::symlink(repo.join(rel), link).expect("symlink program");
    }
    let env_lib = format!(
        ". {}\nCHATBOTRS_BOT_ENV_FILE={}\nrequire_runtime_secret_files() {{ :; }}\n",
        quote_path(&repo.join("scripts/lib/chatbotrs-runtime-env.sh")),
        quote_path(&secrets.join("bot.env"))
    );
    write_file(
        &root.join("scripts/lib/chatbotrs-runtime-env.sh"),
        &env_lib,
        0o600,
    );
    write_file(
        &root.join("scripts/lib/chatbotrs-build-metadata.sh"),
        fakes::BUILD_METADATA_STUB,
        0o600,
    );
    let fake = root.join("fake-bin");
    for (name, content) in [
        ("podman", fakes::PODMAN),
        ("systemctl", fakes::SYSTEMCTL),
        ("journalctl", fakes::JOURNALCTL),
        ("quadlet", fakes::QUADLET),
        ("id", fakes::ID),
        ("python3", fakes::PROVENANCE),
    ] {
        write_file(&fake.join(name), content, 0o700);
    }
    fake
}

fn write_inputs(root: &Path, secrets: &Path) {
    let bot_env = format!(
        "DATABASE_URL=postgres://chatbot_runtime@postgres:5432/chatbot?sslmode=verify-full\nIRIS_BASE_URL=https://iris.example.test\nIRIS_BOT_TOKEN={}\nIRIS_WEBHOOK_TOKEN={}\nSERVER_PORT=31001\nVALKEY_USERNAME=chatbotrs-cache\nVALKEY_PASSWORD_FILE=/run/chatbotrs/secrets/valkey-cache-password\nVALKEY_TLS_CA_FILE=/run/chatbotrs/certs/iris-ca.pem\nVALKEY_URL=rediss://100.100.1.8:16380\n",
        canary("IRIS_BOT_TOKEN"),
        canary("IRIS_WEBHOOK_TOKEN")
    );
    write_file(&secrets.join("bot.env"), &bot_env, 0o600);
    write_file(&root.join("logs/bot-chatbotrs.log"), "", 0o600);
    private_dir(&root.join("tmp"));
}

pub fn assert_order(events: &[String], want: &[String]) {
    let mut next = 0;
    for event in events {
        if want.get(next) == Some(event) {
            next += 1;
        }
    }
    assert!(
        next == want.len(),
        "event {:?} missing or out of order:\n{}",
        want.get(next),
        events.join("\n")
    );
}

pub fn count(events: &[String], prefix: &str) -> usize {
    events
        .iter()
        .filter(|event| event.starts_with(prefix))
        .count()
}

pub fn absent(path: &Path) -> bool {
    !exists(path)
}
