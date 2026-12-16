use std::collections::BTreeMap;
use std::path::Path;

use crate::support::{
    Outcome, bash, combined, exists, mode, quote_path, read_text, repo_root, temp_dir, write_file,
};

const QUADLET_GENERATOR: &str = "/usr/libexec/podman/quadlet";

pub fn deploy_libs(body: &str) -> Outcome {
    let root = repo_root();
    let mut prefix = format!("set -euo pipefail\nROOT_DIR={}\n", quote_path(&root));
    for lib in [
        "chatbotrs-runtime-env.sh",
        "chatbotrs-image-candidate.sh",
        "chatbotrs-quadlet.sh",
    ] {
        prefix.push_str("source ");
        prefix.push_str(&quote_path(&root.join("scripts/lib").join(lib)));
        prefix.push('\n');
    }
    combined(bash(&format!("{prefix}{body}")))
}

const INSTALL_AND_GENERATE: &str = r#"
install_chatbotrs_quadlet_units
for unit in chatbotrs-{bot,bot-preflight}; do
  dir="${CHATBOTRS_QUADLET_DIR%/*}/$unit.container.d"
  install -d -m 0755 "$dir"
  printf '[Container]\nSecurityLabelLevel=s0:c902,c903\n' | install -m 0644 /dev/stdin "$dir/50-mcs-level.conf"
done
mkdir "$attempt/live"
QUADLET_UNIT_DIRS="${CHATBOTRS_QUADLET_DIR%/*}" "$CHATBOTRS_QUADLET_GENERATOR" -no-kmsg-log "$attempt/live"
for unit in "$attempt/live/"*.service; do
  printf -- '---%s---\n' "${unit##*/}"
  grep '^ExecStart=' "$unit"
done
"#;

fn exec_starts(output: &str) -> BTreeMap<String, String> {
    let mut starts = BTreeMap::new();
    let mut unit = String::new();
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("---") {
            name.trim_end_matches("---").clone_into(&mut unit);
        } else if let Some(args) = line.strip_prefix("ExecStart=").filter(|_| !unit.is_empty()) {
            starts.insert(unit.clone(), args.to_owned());
        }
    }
    starts
}

fn install_fixture() -> BTreeMap<String, String> {
    assert!(
        Path::new(QUADLET_GENERATOR).exists(),
        "Podman Quadlet generator required"
    );
    let dir = temp_dir();
    let attempt = temp_dir();
    let target = dir.path().join("etc/containers/systemd/chat-bot-rs");
    let stale = target.join("chatbotrs-valkey.container");
    write_file(&stale, "[Container]\nImage=localhost/removed:1\n", 0o600);
    let outcome = deploy_libs(&format!(
        "CHATBOTRS_QUADLET_DIR={}\nattempt={}\n{INSTALL_AND_GENERATE}",
        quote_path(&target),
        quote_path(attempt.path())
    ));
    assert!(outcome.ok(), "install/dry-run failed: {}", outcome.output);
    assert!(!exists(&stale), "stale unit survived reinstall");
    exec_starts(&outcome.output)
}

fn assert_args(starts: &BTreeMap<String, String>, unit: &str, want: &[&str], forbidden: &[&str]) {
    let args = starts
        .get(unit)
        .unwrap_or_else(|| panic!("generator output is missing {unit}"));
    for fragment in want {
        assert!(args.contains(fragment), "{unit} is missing {fragment}");
    }
    for fragment in forbidden {
        assert!(
            !args.contains(fragment),
            "{unit} must not reference {fragment}"
        );
    }
}

#[test]
fn bot_checks_only_local_liveness_during_startup_and_regular_probes() {
    let starts = install_fixture();
    let command = r#""[\"/app/healthcheck\",\"--container\",\"https://127.0.0.1:31001/health\"]""#;
    assert_args(
        &starts,
        "chatbotrs-bot.service",
        &[
            &format!("--health-cmd {command}"),
            &format!("--health-startup-cmd {command}"),
            "--health-interval 30s",
            "--health-retries 3",
            "--health-on-failure stop",
        ],
        &["https://127.0.0.1:31001/ready"],
    );
}

#[test]
fn install_separates_credentials() {
    let starts = install_fixture();
    assert_eq!(
        starts.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "chatbotrs-bot-preflight.service",
            "chatbotrs-bot.service",
            "chatbotrs-network.service"
        ]
    );
    for unit in ["chatbotrs-bot.service", "chatbotrs-bot-preflight.service"] {
        assert_args(
            &starts,
            unit,
            &["--security-opt label=level:s0:c902,c903 "],
            &[],
        );
    }
    assert_args(
        &starts,
        "chatbotrs-bot.service",
        &[
            "--env-file /etc/stack-secrets/chatbotrs/bot.env",
            "--env-file /var/lib/chat-bot-rs/bot-interpolated.env",
            "--user ${CHATBOTRS_UID}:${CHATBOTRS_GID}",
        ],
        &[
            "/etc/stack-secrets/chatbotrs/migrator",
            "common.env",
            "PGAPPNAME",
        ],
    );
    assert_args(
        &starts,
        "chatbotrs-bot-preflight.service",
        &[
            "--env-file /etc/stack-secrets/chatbotrs/bot.env",
            "--env-file /var/lib/chat-bot-rs/bot-interpolated.env.candidate",
        ],
        &[
            "/etc/stack-secrets/chatbotrs/migrator",
            "common.env",
            "--publish",
        ],
    );
}

#[test]
fn install_keeps_previous_units_when_dry_run_fails() {
    let dir = temp_dir();
    let target = dir.path().join("systemd/chat-bot-rs");
    let previous = target.join("chatbotrs-bot.container");
    write_file(&previous, "previous", 0o600);
    let outcome = deploy_libs(&format!(
        "CHATBOTRS_QUADLET_DIR={}\nCHATBOTRS_QUADLET_GENERATOR=false\ninstall_chatbotrs_quadlet_units\n",
        quote_path(&target)
    ));
    assert!(
        !outcome.ok() && outcome.contains("nothing was installed"),
        "{}",
        outcome.output
    );
    assert_eq!(read_text(&previous), "previous");
}

fn chmod_dir(path: &Path, bits: u32) {
    std::fs::create_dir_all(path).expect("create dir");
    std::fs::set_permissions(
        path,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(bits),
    )
    .expect("chmod dir");
}

fn seed_vault_gate_dropins(target: &Path) {
    chmod_dir(target, 0o755);
    for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
        let dir = target.join(format!("{unit}.container.d"));
        let dropin = dir.join("50-iris-vault-gate.conf");
        write_file(&dropin, &crate::flow::Flow::vault_gate_dropin(unit), 0o644);
        chmod_dir(&dir, 0o755);
    }
}

fn assert_generated_vault_gate_unit(target: &Path, live: &Path, unit: &str) {
    let dropin = target.join(format!("{unit}.container.d/50-iris-vault-gate.conf"));
    assert!(exists(&dropin), "missing preserved drop-in for {unit}");
    assert_eq!(mode(&dropin), 0o644);
    assert_eq!(
        read_text(&dropin),
        crate::flow::Flow::vault_gate_dropin(unit)
    );

    let generated = read_text(&live.join(format!("{unit}.service")));
    let gate = format!("iris-vault-gate@{unit}.service");
    let condition = format!(
        "ExecCondition=+/bin/sh -c '/usr/bin/systemctl start --no-ask-password {gate} || exit 255'"
    );
    for line in [format!("Wants={gate}"), format!("After={gate}"), condition] {
        assert!(
            generated.contains(&line),
            "{unit}.service missing {line:?}:\n{generated}"
        );
    }
}

#[test]
fn install_preserves_verified_vault_gate_dropins() {
    assert!(
        Path::new(QUADLET_GENERATOR).exists(),
        "Podman Quadlet generator required"
    );
    let dir = temp_dir();
    let root = dir.path().canonicalize().expect("canonical temp dir");
    let attempt = temp_dir();
    let target = root.join("etc/containers/systemd/chat-bot-rs");
    seed_vault_gate_dropins(&target);
    let stale = target.join("chatbotrs-valkey.container");
    write_file(&stale, "[Container]\nImage=localhost/removed:1\n", 0o600);

    let outcome = deploy_libs(&format!(
        "CHATBOTRS_QUADLET_DIR={}\nattempt={}\n{INSTALL_AND_GENERATE}",
        quote_path(&target),
        quote_path(attempt.path())
    ));
    assert!(outcome.ok(), "install/dry-run failed: {}", outcome.output);
    assert!(!exists(&stale), "stale unit survived reinstall");

    let live = attempt.path().join("live");
    for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
        assert_generated_vault_gate_unit(&target, &live, unit);
    }
}

fn corrupt_vault_gate_fixture(root: &Path, target: &Path, kind: &str) {
    let bot_dropin = target.join("chatbotrs-bot.container.d/50-iris-vault-gate.conf");
    let preflight_dropin =
        target.join("chatbotrs-bot-preflight.container.d/50-iris-vault-gate.conf");
    match kind {
        "partial" => std::fs::remove_file(&preflight_dropin).expect("remove preflight dropin"),
        "drifted" => write_file(&bot_dropin, "[Unit]\nWants=tampered.service\n", 0o644),
        "symlink" => {
            let outside = root.join("outside-gate.conf");
            write_file(
                &outside,
                &crate::flow::Flow::vault_gate_dropin("chatbotrs-bot"),
                0o644,
            );
            std::fs::remove_file(&bot_dropin).expect("remove bot dropin");
            std::os::unix::fs::symlink(&outside, &bot_dropin).expect("symlink dropin");
        }
        "world-writable" => {
            std::fs::set_permissions(
                &bot_dropin,
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o666),
            )
            .expect("chmod 0666");
        }
        "unmanaged-dropin" => {
            let extra = target.join("chatbotrs-bot.container.d/99-custom.conf");
            write_file(&extra, "[Container]\nEnvironment=CUSTOM=1\n", 0o644);
        }
        "unexpected-dir" => chmod_dir(&target.join("unexpected.container.d"), 0o755),
        _ => panic!("unknown fixture corruption: {kind}"),
    }
    chmod_dir(&target.join("chatbotrs-bot.container.d"), 0o755);
    chmod_dir(&target.join("chatbotrs-bot-preflight.container.d"), 0o755);
}

#[test]
fn install_rejects_invalid_or_partial_vault_gate_dropins() {
    for kind in [
        "partial",
        "drifted",
        "symlink",
        "world-writable",
        "unmanaged-dropin",
        "unexpected-dir",
    ] {
        let dir = temp_dir();
        let root = dir.path().canonicalize().expect("canonical temp dir");
        let target = root.join("etc/containers/systemd/chat-bot-rs");
        seed_vault_gate_dropins(&target);
        let sentinel = target.join("chatbotrs-bot.container");
        write_file(&sentinel, "previous", 0o644);
        chmod_dir(&target, 0o755);
        corrupt_vault_gate_fixture(&root, &target, kind);

        let outcome = deploy_libs(&format!(
            "CHATBOTRS_QUADLET_DIR={}\nCHATBOTRS_QUADLET_GENERATOR=true\ninstall_chatbotrs_quadlet_units\n",
            quote_path(&target)
        ));
        assert!(
            !outcome.ok(),
            "{kind} was accepted unexpectedly:\n{}",
            outcome.output
        );
        assert_eq!(read_text(&sentinel), "previous", "{kind} mutated target");
    }
}

#[test]
fn install_recovers_vault_gate_dropins_from_previous_dir() {
    let dir = temp_dir();
    let root = dir.path().canonicalize().expect("canonical temp dir");
    let target = root.join("etc/containers/systemd/chat-bot-rs");
    let previous = root.join("etc/containers/.chatbotrs-quadlet.previous");
    seed_vault_gate_dropins(&previous);

    let outcome = deploy_libs(&format!(
        "CHATBOTRS_QUADLET_DIR={}\nCHATBOTRS_QUADLET_GENERATOR=true\ninstall_chatbotrs_quadlet_units\n",
        quote_path(&target)
    ));
    assert!(outcome.ok(), "{}", outcome.output);
    for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
        let dropin = target.join(format!("{unit}.container.d/50-iris-vault-gate.conf"));
        assert!(exists(&dropin), "missing recovered drop-in for {unit}");
        assert_eq!(
            read_text(&dropin),
            crate::flow::Flow::vault_gate_dropin(unit)
        );
    }
}

struct Rendering {
    common: &'static str,
    shell: &'static str,
    want: &'static [&'static str],
    error: &'static str,
}

impl Rendering {
    fn check(&self) {
        let dir = temp_dir();
        let common = dir.path().join("common.env");
        write_file(&common, self.common, 0o600);
        let out = dir.path().join("state/bot-interpolated.env");
        let outcome = deploy_libs(&format!(
            "CHATBOTRS_COMMON_ENV_FILE={}\n{}render_chatbotrs_bot_interpolated_env\nwrite_chatbotrs_bot_interpolated_env {}\n",
            quote_path(&common),
            self.shell,
            quote_path(&out)
        ));
        assert!(
            !outcome.contains("secret-canary") && !outcome.contains("superuser-canary"),
            "{}",
            outcome.output
        );
        if !self.error.is_empty() {
            assert!(
                !outcome.ok() && outcome.contains(self.error),
                "want {}: {}",
                self.error,
                outcome.output
            );
            return;
        }
        assert!(outcome.ok(), "{}", outcome.output);
        assert_rendered(&out, self.want);
    }
}

fn assert_rendered(out: &Path, want: &[&str]) {
    let rendered = read_text(out);
    for line in want {
        assert!(rendered.contains(line), "rendered env is missing {line:?}");
    }
    assert!(!rendered.contains("POSTGRES_PASSWORD"));
    assert_eq!(mode(out), 0o600);
}

#[test]
fn bot_interpolated_env_matches_compose_semantics() {
    let cases = [
        Rendering {
            common: "IMAGE_QUOTA_DAILY=\"10\"\nOPENAI_API_KEY='secret-canary'\nPOSTGRES_PASSWORD=superuser-canary\n",
            shell: "",
            want: &[
                "IMAGE_QUOTA_DAILY=10\n",
                "OPENAI_API_KEY=secret-canary\n",
                "LOG_MAX_SIZE_MB=5\n",
                "LOG_LEVEL=\n",
                "CHAT_PROVIDER=vertex\n",
                "CHAT_MODEL=gemini-4-neon\n",
                "HEALTHCHECK_SERVER_NAME=chatbotrs.kapu.ts.net\n",
            ],
            error: "",
        },
        Rendering {
            common: "IMAGE_QUOTA_DAILY=10\nCHAT_MODEL=leftover-model\nCHATBOTRS_CHAT_PROVIDER=openai\n",
            shell: "IMAGE_QUOTA_DAILY=25 ",
            want: &[
                "IMAGE_QUOTA_DAILY=25\n",
                "CHAT_PROVIDER=openai\n",
                "CHAT_MODEL=gemini-4-neon\n",
            ],
            error: "",
        },
        Rendering {
            common: "IMAGE_QUOTA_DAILY=10\nOPENAI_API_KEY=secret-canary\n",
            shell: "OPENAI_API_KEY= OPENAI_API_KEY_FILE=/run/chatbotrs/secrets/openai ",
            want: &[
                "OPENAI_API_KEY=\n",
                "OPENAI_API_KEY_FILE=/run/chatbotrs/secrets/openai\n",
            ],
            error: "",
        },
        Rendering {
            common: "LOG_LEVEL=debug\n",
            shell: "",
            want: &[],
            error: "IMAGE_QUOTA_DAILY must be set",
        },
    ];
    for case in &cases {
        case.check();
    }
}

const FAKE_PODMAN: &str = r#"
fixture_bot='cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc'
fixture_running='085329dbeb20e68f3eb57a46c47b3b38f9bf912163897e64d1a6dd6fab9c31d0'
podman() {
  case "$1 ${2:-}" in
    "inspect --format") printf '%s\n' "$fixture_running" ;;
    "image inspect")
      case "$4|$5" in
        '{{.Id}}|localhost/chat-bot-rs-bot:local') printf '%s\n' "$fixture_bot" ;;
        '{{.Id}}|'*) return 125 ;;
        '{{.Os}}/{{.Architecture}}|'*) printf '%s\n' "${FIXTURE_PLATFORM:-linux/arm64}" ;;
        *) return 98 ;;
      esac ;;
    *) return 99 ;;
  esac
}
verify_container_image_provenance() { :; }
CHATBOTRS_TARGET_PLATFORM=linux/arm64
CHATBOTRS_IMAGE_REF=localhost/chat-bot-rs-bot:local
"#;

#[test]
fn image_binding() {
    let cases = [
        (
            "resolve_and_bind_chatbotrs_candidate_image\n[[ $CHATBOTRS_CANDIDATE_IMAGE_ID == sha256:$fixture_bot ]]\n",
            "",
        ),
        (
            "FIXTURE_PLATFORM=linux/amd64\nresolve_and_bind_chatbotrs_candidate_image\n",
            "does not match target linux/arm64",
        ),
        (
            "fixture_running=$fixture_bot\nCHATBOTRS_CANDIDATE_IMAGE_ID=sha256:$fixture_bot\nverify_running_chatbotrs_candidate_image chatbotrs-bot\n",
            "",
        ),
        (
            "CHATBOTRS_CANDIDATE_IMAGE_ID=sha256:$fixture_bot\nverify_running_chatbotrs_candidate_image chatbotrs-bot\n",
            "differs from the bound candidate",
        ),
    ];
    for (body, error) in cases {
        let outcome = deploy_libs(&format!("{FAKE_PODMAN}{body}"));
        if error.is_empty() {
            assert!(outcome.ok(), "{body}: {}", outcome.output);
        } else {
            assert!(
                !outcome.ok() && outcome.contains(error),
                "want {error}: {}",
                outcome.output
            );
        }
    }
}

#[test]
fn state_file_rejects_unsafe_values() {
    let dir = temp_dir();
    let state = dir.path().join("state");
    let prefix = format!(
        "CHATBOTRS_STATE_DIR={}\nCHATBOTRS_STATE_FILE=\"$CHATBOTRS_STATE_DIR/quadlet.env\"\n",
        quote_path(&state)
    );
    let outcome = deploy_libs(&format!(
        "{prefix}write_chatbotrs_state_file CHATBOTRS_UID=1000 TAILSCALE_BIND_IP=192.0.2.10\n"
    ));
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(mode(&state.join("quadlet.env")), 0o600);
    for value in [
        "'CHATBOTRS_ROOT=/opt/with space'",
        "'CHATBOTRS_ROOT=$HOME'",
        "'CHATBOTRS_IMAGE='",
    ] {
        let outcome = deploy_libs(&format!("{prefix}write_chatbotrs_state_file {value}\n"));
        assert!(
            !outcome.ok(),
            "unsafe state {value} was accepted: {}",
            outcome.output
        );
    }
}

#[test]
fn writer_stop_distinguishes_container_presence() {
    let cases = [
        ("podman() { return 1; }", false),
        ("podman() { return 125; }", true),
        (
            "podman() { if [[ $1 == container ]]; then return 0; fi; printf exited; }",
            false,
        ),
        (
            "podman() { if [[ $1 == container ]]; then return 0; fi; printf running; }",
            true,
        ),
    ];
    for (fake, rejected) in cases {
        let outcome = deploy_libs(&format!(
            "systemctl() {{ :; }}\n{fake}\nstop_chatbotrs_writer\n"
        ));
        assert_eq!(!outcome.ok(), rejected, "{fake}: {}", outcome.output);
    }
}

#[test]
fn keeps_recovery_generation() {
    let dir = temp_dir();
    let state = dir.path();
    write_file(&state.join("quadlet.env"), "GENERATION=second\n", 0o600);
    write_file(&state.join("bot.env"), "IMAGE_QUOTA_DAILY=12\n", 0o600);
    let outcome = deploy_libs(&format!(
        r#"CHATBOTRS_STATE_DIR={}
CHATBOTRS_STATE_FILE="$CHATBOTRS_STATE_DIR/quadlet.env"
CHATBOTRS_BOT_INTERPOLATED_ENV_FILE="$CHATBOTRS_STATE_DIR/bot.env"
CHATBOTRS_QUADLET_DIR="$CHATBOTRS_STATE_DIR/systemd/chat-bot-rs"
keep_previous_chatbotrs_host_files
printf 'GENERATION=third\n' >"$CHATBOTRS_STATE_FILE"
preserve_previous_chatbotrs_install
"#,
        quote_path(state)
    ));
    assert!(outcome.ok(), "{}", outcome.output);
    assert_eq!(
        read_text(&state.join("quadlet.env.rollback")),
        "GENERATION=second\n"
    );
    assert_eq!(
        read_text(&state.join("bot.env.rollback")),
        "IMAGE_QUOTA_DAILY=12\n"
    );
}
