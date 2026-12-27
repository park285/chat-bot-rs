use std::fs::File;

use crate::flow::{
    BOT_SERVICE, FRESH_INSTALL, Flow, NEW_IMAGE, NO_BUILD, OLD_IMAGE, STATE_INIT, absent,
    assert_order, count, image,
};
use crate::support::{read_text, write_file};

fn sha(id: &str) -> String {
    format!("sha256:{id}")
}

#[test]
fn initializes_state_before_first_writer_start() {
    let flow = Flow::new();
    let old = sha(OLD_IMAGE);
    let events = flow.must_deploy(&[&image(OLD_IMAGE)]);
    assert_order(
        &events,
        &[
            "quadlet -dryrun".to_owned(),
            format!("systemctl mask {BOT_SERVICE} deployed="),
            "systemctl daemon-reload".to_owned(),
            format!(
                "systemctl start chatbotrs-bot-preflight.service candidate={old} deployed={old}"
            ),
            format!("systemctl mask --now {BOT_SERVICE} deployed={old}"),
            STATE_INIT.to_owned(),
            "templates-init".to_owned(),
            "templates-check".to_owned(),
            format!("systemctl unmask {BOT_SERVICE}"),
            format!("systemctl start {BOT_SERVICE} image={old}"),
        ],
    );
    assert_eq!(
        count(&events, &format!("systemctl start {BOT_SERVICE}")),
        1,
        "{}",
        events.join("\n")
    );
    assert!(!flow.exists("bot-masked") && flow.state_db_exists());
    assert!(absent(&flow.state_dir().join("fresh-install.pending")));
}

#[test]
fn stops_writer_before_image_switch() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    let (old, new) = (sha(OLD_IMAGE), sha(NEW_IMAGE));
    let events = flow.must_deploy(&[&image(NEW_IMAGE)]);
    assert_order(
        &events,
        &[
            "quadlet -dryrun".to_owned(),
            "systemctl daemon-reload".to_owned(),
            format!(
                "systemctl start chatbotrs-bot-preflight.service candidate={new} deployed={old}"
            ),
            "templates-check".to_owned(),
            format!("systemctl mask --now {BOT_SERVICE} deployed={old}"),
            format!("systemctl unmask {BOT_SERVICE}"),
            format!("systemctl start {BOT_SERVICE} image={new}"),
        ],
    );
    assert_eq!(count(&events, "podman run"), 1, "{}", events.join("\n"));
    assert_eq!(count(&events, STATE_INIT), 0);
    assert_eq!(count(&events, &format!("systemctl start {BOT_SERVICE}")), 1);
    assert_eq!(flow.state_image(), new);
    assert!(!flow.exists("bot-masked"));
}

#[test]
fn verifies_candidate_binaries_before_install() {
    let flow = Flow::new();
    let events = flow.must_deploy(&[&image(OLD_IMAGE)]);
    assert_order(
        &events,
        &[
            format!("probe-created {}", sha(OLD_IMAGE)),
            "provenance chat-bot".to_owned(),
            "provenance healthcheck".to_owned(),
            format!("podman rm -f {:064}", 7),
            "quadlet -dryrun".to_owned(),
        ],
    );
}

#[test]
fn rejects_foreign_candidate_binary_before_side_effects() {
    for binary in ["chat-bot", "healthcheck"] {
        let flow = Flow::new();
        flow.must_deploy(&[&image(OLD_IMAGE)]);
        let state_before = flow.state();
        let reject = format!("FAKE_PROVENANCE_REJECT={binary}");
        let outcome = flow.deploy(&[&image(NEW_IMAGE), &reject]);
        let events = flow.events();
        assert!(
            outcome.code() == Some(42)
                && outcome.contains(&format!("/{binary}: fixture rejected"))
                && flow.exists("bot-active")
                && count(&events, "systemctl") == 0
                && count(&events, "quadlet") == 0
                && count(&events, "podman rm -f ") == 1,
            "{}\n{}",
            outcome.output,
            events.join("\n")
        );
        assert_eq!(flow.state(), state_before);
    }
}

#[test]
fn cancellation_waits_for_probe_cleanup_before_unlocking() {
    for failure in ["interrupt", "group", "inspect-signal", "remove-signal"] {
        for (signal, code) in [("HUP", 129), ("INT", 130), ("TERM", 143)] {
            let flow = Flow::new();
            let outcome = flow.deploy_with(
                &[NO_BUILD, FRESH_INSTALL],
                &[
                    &image(NEW_IMAGE),
                    &format!("FAKE_PROBE_FAILURE={failure}"),
                    &format!("FAKE_SIGNAL={signal}"),
                ],
            );
            assert_eq!(
                outcome.code(),
                Some(code),
                "{failure} {signal}: {}",
                outcome.output
            );
            assert_eq!(flow.exists("verifier-pid"), failure == "interrupt");
            assert!(!flow.exists("verifier-expired"), "{failure} {signal}");
            assert!(
                !flow.exists("probe"),
                "{failure} {signal}: {}",
                outcome.output
            );
            assert!(flow.root.join("tmp").read_dir().unwrap().next().is_none());
            File::open(flow.state_dir().join(".redeploy.lock"))
                .unwrap()
                .try_lock()
                .unwrap();
            let events = flow.events();
            assert_eq!(count(&events, "podman rm -f "), 1);
            assert_eq!(count(&events, "quadlet"), 0);
            assert_eq!(count(&events, "systemctl"), 0);
        }
    }
}

#[test]
fn preserves_unrelated_container_on_probe_name_collision() {
    let flow = Flow::new();
    let outcome = flow.deploy(&[&image(NEW_IMAGE), "FAKE_PROBE_FAILURE=foreign"]);
    assert!(!outcome.ok() && outcome.contains("could not confirm probe ownership"));
    assert!(flow.exists("probe"));
    assert_eq!(count(&flow.events(), "podman rm"), 0);
}

#[test]
fn cleans_up_and_aborts_before_install_on_probe_failure() {
    for (failure, message) in [
        ("create", "could not create a stopped probe"),
        ("extract", "could not extract candidate"),
        ("remove", "could not remove probe container"),
    ] {
        let flow = Flow::new();
        let outcome = flow.deploy_with(
            &[NO_BUILD, FRESH_INSTALL],
            &[&image(NEW_IMAGE), &format!("FAKE_PROBE_FAILURE={failure}")],
        );
        let events = flow.events();
        assert!(!outcome.ok(), "{failure}: {}", outcome.output);
        assert!(outcome.contains(message), "{}", outcome.output);
        assert_eq!(flow.exists("probe"), failure == "remove");
        assert_eq!(count(&events, "podman rm -f "), 1, "{events:?}");
        assert_eq!(count(&events, "quadlet"), 0, "{events:?}");
        assert_eq!(count(&events, "systemctl"), 0, "{events:?}");
        assert!(
            flow.root
                .join("tmp")
                .read_dir()
                .expect("read tmp")
                .next()
                .is_none()
        );
    }
}

#[test]
fn owns_checked_out_log_directory() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(NEW_IMAGE)]);
    assert_eq!(crate::support::mode(&flow.root.join("logs")), 0o750);
}

#[test]
fn restores_previous_install_when_preflight_fails() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    let marker = flow.quadlet_dir.join("previous-install");
    write_file(&marker, "", 0o600);
    let state_before = flow.state();
    let bot_env = flow.state_dir().join("bot-interpolated.env");
    let bot_env_before = read_text(&bot_env);
    let outcome = flow.deploy(&[
        &image(NEW_IMAGE),
        "FAKE_FAIL_UNIT=chatbotrs-bot-preflight.service",
        "IMAGE_QUOTA_DAILY=25",
    ]);
    let events = flow.events();
    assert!(
        !outcome.ok()
            && count(&events, "systemctl mask") == 0
            && count(&events, "systemctl unmask") == 0
            && flow.exists("bot-active"),
        "{}\n{}",
        outcome.output,
        events.join("\n")
    );
    assert!(marker.exists());
    assert_eq!(flow.state(), state_before);
    assert_eq!(read_text(&bot_env), bot_env_before);
    assert_eq!(
        read_text(&flow.fake_state.join("live-env-at-preflight")),
        bot_env_before
    );
    assert!(
        read_text(&flow.fake_state.join("candidate-env-at-preflight"))
            .contains("IMAGE_QUOTA_DAILY=25\n")
    );
    assert_order(
        &events,
        &[
            format!(
                "systemctl start chatbotrs-bot-preflight.service candidate={} deployed={}",
                sha(NEW_IMAGE),
                sha(OLD_IMAGE)
            ),
            "systemctl daemon-reload".to_owned(),
        ],
    );
    flow.must_deploy(&[&image(NEW_IMAGE)]);
    assert_eq!(
        previous_copies(flow.state_dir()),
        Vec::<std::path::PathBuf>::new()
    );
}

fn previous_copies(dir: impl AsRef<std::path::Path>) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .expect("state dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".previous"))
        .map(|entry| entry.path())
        .collect()
}

#[test]
fn installs_nothing_when_dry_run_fails() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    let marker = flow.quadlet_dir.join("previous-install");
    write_file(&marker, "", 0o600);
    let state_before = flow.state();
    let bot_env = flow.state_dir().join("bot-interpolated.env");
    let bot_env_before = read_text(&bot_env);
    let outcome = flow.deploy(&[
        &image(NEW_IMAGE),
        "FAKE_QUADLET_FAIL=1",
        "IMAGE_QUOTA_DAILY=25",
    ]);
    assert!(
        !outcome.ok() && outcome.contains("nothing was installed"),
        "{}",
        outcome.output
    );
    assert!(marker.exists());
    assert_eq!(flow.state(), state_before);
    assert_eq!(read_text(&bot_env), bot_env_before);
    assert_eq!(count(&flow.events(), "systemctl"), 0);
    flow.must_deploy(&[&image(NEW_IMAGE), "IMAGE_QUOTA_DAILY=25"]);
    assert!(read_text(&bot_env).contains("IMAGE_QUOTA_DAILY=25\n"));
}

#[test]
fn rejects_concurrent_state_owner() {
    let flow = Flow::new();
    crate::support::private_dir(flow.state_dir());
    let lock = File::create(flow.state_dir().join(".redeploy.lock")).expect("lock file");
    lock.try_lock().expect("hold lock");
    let outcome = flow.deploy(&[]);
    assert!(
        !outcome.ok() && outcome.contains("another redeploy owns"),
        "{}",
        outcome.output
    );
    assert_eq!(flow.events().join("\n").trim(), "");
    lock.unlock().expect("release lock");
    flow.must_deploy(&[&image(OLD_IMAGE)]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Disposition {
    start: bool,
    attempted: bool,
    masked: bool,
}

struct FreshInstall {
    result: &'static str,
    fresh: bool,
    state: bool,
    expect: Disposition,
}

const fn fresh_install(result: &'static str, flags: [bool; 5]) -> FreshInstall {
    let [fresh, state, start, attempted, masked] = flags;
    FreshInstall {
        result,
        fresh,
        state,
        expect: Disposition {
            start,
            attempted,
            masked,
        },
    }
}

#[test]
fn fresh_install_disposition() {
    let cases = [
        fresh_install("", [false, false, false, false, true]),
        fresh_install("", [false, true, true, false, false]),
        fresh_install("", [true, false, true, true, false]),
        fresh_install("", [true, true, false, false, false]),
        fresh_install("missing-db", [true, false, false, true, true]),
        fresh_install("failed", [true, false, false, true, true]),
        fresh_install("failed-templates", [true, false, false, true, true]),
        fresh_install("unknown", [true, false, false, true, true]),
        fresh_install("writer-returned", [true, false, false, true, true]),
    ];
    for case in cases {
        run_fresh_install(&case);
    }
}

fn run_fresh_install(case: &FreshInstall) {
    let flow = Flow::new();
    let args: &[&str] = if case.fresh {
        &[NO_BUILD, FRESH_INSTALL]
    } else {
        &[NO_BUILD]
    };
    if case.state {
        write_file(&flow.state_db_path(), "", 0o600);
        write_file(&flow.state_dir().join("state/templates.db"), "", 0o600);
    }
    let result = format!("FAKE_INIT_RESULT={}", case.result);
    let env = [image(NEW_IMAGE), result];
    let env: Vec<&str> = env.iter().map(String::as_str).collect();
    let outcome = flow.deploy_with(args, &env);
    flow.assert_no_secret_exposure(&outcome.output);
    let events = flow.events();
    let observed = Disposition {
        start: outcome.ok(),
        attempted: count(&events, STATE_INIT) == 1,
        masked: flow.exists("bot-masked"),
    };
    assert_eq!(
        observed,
        case.expect,
        "{}\n{}",
        outcome.output,
        events.join("\n")
    );
    assert_eq!(flow.exists("bot-active"), case.expect.start);
    assert_followup(&flow, args, &env, case.expect);
}

fn assert_followup(flow: &Flow, args: &[&str], env: &[&str], expect: Disposition) {
    if !expect.start && expect.attempted {
        let retry = flow.deploy_with(args, env);
        assert!(
            !retry.ok() && count(&flow.events(), "systemctl") == 0,
            "unresolved state initialization was retried"
        );
    }
    if !expect.attempted {
        assert!(absent(&flow.state_dir().join("fresh-install.pending")));
    }
}

#[test]
fn orphaned_template_files_stop_fresh_install_before_the_state_ledger() {
    let flow = Flow::new();
    let state = flow.state_dir().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let journal = state.join("templates.db-journal");
    write_file(&journal, "unowned", 0o600);
    let outcome = flow.deploy_with(&[NO_BUILD, FRESH_INSTALL], &[&image(OLD_IMAGE)]);
    assert!(!outcome.ok(), "{}", outcome.output);
    assert!(!flow.state_db_exists());
    assert_eq!(count(&flow.events(), STATE_INIT), 0);
    assert!(!flow.state_dir().join("fresh-install.pending").exists());
    assert_eq!(read_text(&journal), "unowned");
}

#[test]
fn refuses_fresh_install_over_deployed_state() {
    for id in [OLD_IMAGE, NEW_IMAGE] {
        let flow = Flow::new();
        flow.must_deploy(&[&image(OLD_IMAGE)]);
        let state_before = flow.state();
        let outcome = flow.deploy_with(&[NO_BUILD, FRESH_INSTALL], &[&image(id)]);
        let events = flow.events();
        assert!(
            !outcome.ok()
                && outcome.contains("기존 설치에는 신규 상태를 승인할 수 없습니다")
                && flow.exists("bot-active")
                && count(&events, "systemctl mask") == 0
                && count(&events, STATE_INIT) == 0,
            "{}\n{}",
            outcome.output,
            events.join("\n")
        );
        assert_eq!(flow.state(), state_before);
    }
}

#[test]
fn missing_template_database_stops_replacement_before_the_existing_writer() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    std::fs::remove_file(flow.state_dir().join("state/templates.db")).unwrap();
    let outcome = flow.deploy(&[&image(NEW_IMAGE)]);
    assert!(
        !outcome.ok() && outcome.contains("templates init"),
        "{}",
        outcome.output
    );
    assert!(flow.exists("bot-active") && !flow.exists("bot-masked"));
    assert_eq!(count(&flow.events(), "templates-init"), 0);
}

#[test]
fn failed_template_check_keeps_the_initial_installation_on_hold() {
    let flow = Flow::new();
    let failed = flow.deploy_with(
        &[NO_BUILD, FRESH_INSTALL],
        &[&image(NEW_IMAGE), "FAKE_TEMPLATES_CHECK=invalid"],
    );
    assert!(!failed.ok(), "{}", failed.output);
    assert_order(
        &flow.events(),
        &[
            STATE_INIT.to_owned(),
            "templates-init".to_owned(),
            "templates-check".to_owned(),
        ],
    );
    assert!(flow.exists("bot-masked") && !flow.exists("bot-active"));
    assert!(!absent(&flow.state_dir().join("fresh-install.pending")));
}

#[test]
fn invalid_template_publication_keeps_the_previous_writer_running() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    let before = flow.state();
    let failed = flow.deploy(&[&image(NEW_IMAGE), "FAKE_TEMPLATES_CHECK=invalid"]);
    assert!(!failed.ok(), "{}", failed.output);
    let events = flow.events();
    assert_eq!(count(&events, "templates-check"), 1);
    assert_eq!(count(&events, "systemctl mask"), 0);
    assert!(flow.exists("bot-active") && !flow.exists("bot-masked"));
    assert_eq!(flow.state(), before);
}

#[test]
fn missing_state_db_keeps_running_writer() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    std::fs::remove_file(flow.state_db_path()).expect("remove state db");
    let state_before = flow.state();
    let unit = flow.quadlet_dir.join("chatbotrs-bot.container");
    let unit_before = read_text(&unit);
    let outcome = flow.deploy(&[&image(NEW_IMAGE)]);
    let events = flow.events();
    assert!(
        !outcome.ok()
            && outcome.contains("SQLite 상태 DB")
            && flow.exists("bot-active")
            && !flow.exists("bot-masked")
            && count(&events, "systemctl mask") == 0
            && count(&events, "systemctl unmask") == 0,
        "{}\n{}",
        outcome.output,
        events.join("\n")
    );
    assert_eq!(flow.state(), state_before);
    assert_eq!(read_text(&unit), unit_before);
}

fn stage_vault_gate_secret_materialization(flow: &Flow) {
    let secrets = flow.root.join("stack-secrets");
    let common_path = secrets.join("common.env");
    let bot_path = secrets.join("bot.env");
    let updated_common = read_text(&common_path)
        .replace(
            "TAILSCALE_BIND_IP=192.0.2.10\n",
            "TAILSCALE_BIND_IP=192.0.2.99\n",
        )
        .replace("IRIS_PEER_IPV4=192.0.2.20\n", "IRIS_PEER_IPV4=192.0.2.88\n")
        .replace(
            "IMAGE_QUOTA_DAILY=10\n",
            "IMAGE_QUOTA_DAILY=42\nCHATBOTRS_CHAT_PROVIDER=gemini\n",
        );
    let staged_common = flow.fake_state.join("vault-common.env");
    let staged_bot = flow.fake_state.join("vault-bot.env");
    write_file(&staged_common, &updated_common, 0o600);
    write_file(&staged_bot, &read_text(&bot_path), 0o600);
    std::fs::remove_file(&common_path).expect("clear tmpfs common.env");
    std::fs::remove_file(&bot_path).expect("clear tmpfs bot.env");

    let hook = format!(
        "        if [[ \"$unit\" == iris-vault-gate@chatbotrs-bot.service ]]; then\n          cp -- {} {}\n          cp -- {} {}\n        fi\n",
        crate::support::quote_path(&staged_common),
        crate::support::quote_path(&common_path),
        crate::support::quote_path(&staged_bot),
        crate::support::quote_path(&bot_path),
    );
    flow.fake_bin(
        "systemctl",
        &crate::fakes::SYSTEMCTL.replacen(
            "        if [[ \"$unit\" == chatbotrs-bot-preflight.service ]]; then\n",
            &format!("{hook}        if [[ \"$unit\" == chatbotrs-bot-preflight.service ]]; then\n"),
            1,
        ),
    );
}

fn assert_vault_gate_dropins_intact(flow: &Flow) {
    for unit in ["chatbotrs-bot", "chatbotrs-bot-preflight"] {
        let dropin = flow.vault_gate_dropin_path(unit);
        assert!(
            dropin.exists(),
            "missing {unit} vault gate drop-in after redeploy"
        );
        assert_eq!(read_text(&dropin), Flow::vault_gate_dropin(unit));
    }
}

#[test]
fn preserves_vault_gate_dropins_and_refreshes_secrets_before_preflight() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    flow.write_vault_gate_dropins();
    stage_vault_gate_secret_materialization(&flow);

    let (old, new) = (sha(OLD_IMAGE), sha(NEW_IMAGE));
    let events = flow.must_deploy(&[&image(NEW_IMAGE)]);
    assert_order(
        &events,
        &[
            "quadlet -dryrun".to_owned(),
            "systemctl daemon-reload".to_owned(),
            format!(
                "systemctl start iris-vault-gate@chatbotrs-bot.service candidate={old} deployed={old}"
            ),
            format!(
                "systemctl start chatbotrs-bot-preflight.service candidate={new} deployed={old}"
            ),
            format!("systemctl mask --now {BOT_SERVICE} deployed={old}"),
            format!("systemctl unmask {BOT_SERVICE}"),
            format!("systemctl start {BOT_SERVICE} image={new}"),
        ],
    );
    assert_vault_gate_dropins_intact(&flow);

    let quadlet_state = flow.state();
    assert!(
        quadlet_state.contains("TAILSCALE_BIND_IP=192.0.2.99\n"),
        "{quadlet_state}"
    );
    assert!(
        quadlet_state.contains("IRIS_PEER_IPV4=192.0.2.88\n"),
        "{quadlet_state}"
    );

    for file in [
        flow.fake_state.join("candidate-env-at-preflight"),
        flow.state_dir().join("bot-interpolated.env"),
    ] {
        let rendered = read_text(&file);
        assert!(rendered.contains("CHAT_PROVIDER=gemini\n"), "{rendered}");
        assert!(rendered.contains("IMAGE_QUOTA_DAILY=42\n"), "{rendered}");
    }
}

#[test]
fn fresh_install_preserves_preinstalled_vault_gate_dropins_from_empty_tmpfs() {
    let flow = Flow::new();
    flow.write_vault_gate_dropins();
    stage_vault_gate_secret_materialization(&flow);

    let new = sha(NEW_IMAGE);
    let events = flow.must_deploy(&[&image(NEW_IMAGE)]);
    assert_order(
        &events,
        &[
            "quadlet -dryrun".to_owned(),
            format!("systemctl mask {BOT_SERVICE} deployed="),
            "systemctl daemon-reload".to_owned(),
            "systemctl start iris-vault-gate@chatbotrs-bot.service candidate= deployed=".to_owned(),
            format!(
                "systemctl start chatbotrs-bot-preflight.service candidate={new} deployed={new}"
            ),
            STATE_INIT.to_owned(),
            format!("systemctl start {BOT_SERVICE} image={new}"),
        ],
    );
    assert_vault_gate_dropins_intact(&flow);
    assert!(flow.exists("bot-active") && flow.state_db_exists());
}

#[test]
fn vault_gate_failure_before_preflight_keeps_running_writer() {
    let flow = Flow::new();
    flow.must_deploy(&[&image(OLD_IMAGE)]);
    flow.write_vault_gate_dropins();

    let outcome = flow.deploy(&[
        &image(NEW_IMAGE),
        "FAKE_FAIL_UNIT=iris-vault-gate@chatbotrs-bot.service",
    ]);
    assert!(!outcome.ok(), "{}", outcome.output);
    assert!(flow.exists("bot-active") && !flow.exists("bot-masked"));
    assert_eq!(count(&flow.events(), "systemctl mask"), 0);
    assert_eq!(flow.state_image(), sha(OLD_IMAGE));
    assert_vault_gate_dropins_intact(&flow);
}
