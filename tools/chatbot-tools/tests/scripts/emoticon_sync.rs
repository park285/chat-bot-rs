use std::fs;
use std::path::Path;

use crate::support::{
    Outcome, bash, combined, exists, private_dir, quote_path, read_text, script, temp_dir,
    write_file,
};

const FAKES: &str = r#"
installed_mcs_policy() { printf 's0:c902,c903\n'; }
require_chatbotrs_writer_absent() { return 0; }
chmod() { [[ $* == "-R u=rX,go= -- $CHATBOTRS_STATE_DIR/.emoticon-sync."* ]]; }
podman() {
  if [[ $1 == network ]]; then printf '%064d\n' 6; return; fi
  printf '%s\n' "${@/.emoticon-sync.??????/.emoticon-sync.STAGE}" >"$PODMAN_ARGS"
}
"#;

const CALL_AS_REDEPLOY_DOES: &str = r#"
if ! run_chatbotrs_emoticon_sync "$EMOTICONS_DIR"; then exit 1; fi
"#;

const IMPORT_ARGS: &str = "run
--rm
--pull=never
--timeout=900
--read-only
--read-only-tmpfs=false
--userns=auto:size=65536
--user
OWNER
--network
NETWORK_ID
--cap-drop=all
--security-opt=no-new-privileges
--memory=512m
--pids-limit=256
--tmpfs
/tmp:size=64m,mode=1777,noexec,nosuid,nodev
--log-driver=none
--security-opt
label=level:s0:c902,c903
--env-file
/secrets/bot.env
--env-file
/state/bot.env
--env
STATE_DB_PATH=/app/state/chatbotrs-state.db
--add-host
iris.example.test:192.0.2.20
--volume
/srv/chat-bot-rs/logs:/app/logs
--volume
STATE_DIR/state:/app/state:idmap
--volume
STATE_DIR/.emoticon-sync.STAGE:/run/chatbotrs/emoticons-import:ro,idmap,Z
--entrypoint
/app/chat-bot
sha256:candidate
sync-emoticons
-dir
/run/chatbotrs/emoticons-import
-migrate
";

fn sync(dir: &Path, overrides: &str) -> Outcome {
    write_file(
        &dir.join("quadlet/chatbotrs.network"),
        "[Network]\nNetworkName=chat-bot-rs_default\n",
        0o600,
    );
    write_file(
        &dir.join("quadlet/chatbotrs-runtime.conf"),
        "[Container]\nEnvironment=STATE_DB_PATH=/app/state/chatbotrs-state.db\nAddHost=iris.example.test:${IRIS_PEER_IPV4}\nVolume=${CHATBOTRS_ROOT}/logs:/app/logs\nVolume=/var/lib/chat-bot-rs/state:/app/state:idmap\n",
        0o600,
    );
    write_file(&dir.join("emoticons/pack/manifest.json"), "{}\n", 0o600);
    private_dir(&dir.join("state"));
    let source = quote_path(&script("scripts/lib/chatbotrs-state-origin.sh"));
    let mut command = bash(&format!(
        "set -euo pipefail\nCHATBOTRS_UID=$(id -u)\nCHATBOTRS_GID=$(id -g)\nsource {source}\n{FAKES}\n{overrides}\n{CALL_AS_REDEPLOY_DOES}"
    ));
    command
        .env("ROOT_DIR", "/srv/chat-bot-rs")
        .env("IRIS_PEER_IPV4", "192.0.2.20")
        .env("CHATBOTRS_QUADLET_DIR", dir.join("quadlet"))
        .env("CHATBOTRS_STATE_DIR", dir.join("state"))
        .env("CHATBOTRS_BOT_ENV_FILE", "/secrets/bot.env")
        .env("CHATBOTRS_BOT_INTERPOLATED_ENV_FILE", "/state/bot.env")
        .env("CHATBOTRS_CANDIDATE_IMAGE_ID", "sha256:candidate")
        .env("EMOTICONS_DIR", dir.join("emoticons"))
        .env("PODMAN_ARGS", dir.join("podman-args"));
    combined(command)
}

fn assert_no_stage(dir: &Path) {
    let left = fs::read_dir(dir.join("state")).expect("state dir").count();
    assert_eq!(left, 0, "staging directory survived");
}

#[test]
fn failed_step_stops_the_sync_before_the_import() {
    let mut accepted = Vec::new();
    for step in [
        "sed",
        "installed_mcs_policy",
        "mktemp",
        "cp",
        "chown",
        "chmod",
        "require_chatbotrs_writer_absent",
    ] {
        let dir = temp_dir();
        let outcome = sync(dir.path(), &format!("{step}() {{ return 1; }}"));
        if outcome.ok() || exists(&dir.path().join("podman-args")) {
            accepted.push(step);
        }
        assert_no_stage(dir.path());
    }
    assert!(accepted.is_empty(), "import ran after failed {accepted:?}");
}

#[test]
fn import_receives_the_runtime_container_arguments() {
    let dir = temp_dir();
    let outcome = sync(dir.path(), "");
    assert!(outcome.ok(), "{}", outcome.output);
    let state = dir.path().join("state");
    let owner = combined(bash("printf '%s:%s' \"$(id -u)\" \"$(id -g)\"")).output;
    let expected = IMPORT_ARGS
        .replace("OWNER", &owner)
        .replace("NETWORK_ID", &format!("{:064}", 6))
        .replace("STATE_DIR", state.to_str().expect("UTF-8 path"));
    assert_eq!(read_text(&dir.path().join("podman-args")), expected);
    assert_no_stage(dir.path());
}
