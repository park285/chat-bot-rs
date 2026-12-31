use std::io::{BufWriter, Cursor};

use chatbot_state::storage::statedb;
use sqlitedb::WriteOptions;
use tokio_util::sync::CancellationToken;

use super::super::cli::FLAGS;
use super::super::flags::FlagSet;
use super::super::resolve::{DECISIVE_IDS, parse_ids};
use super::super::{Environment, Invocation, Logging, Production, execute};
use super::support::{Fixture, command};

fn main_usage() -> String {
    FlagSet {
        name: "chat-bot",
        specs: FLAGS,
    }
    .usage()
}

#[tokio::test]
async fn fresh_install_records_the_origin_once() {
    let fixture = Fixture::new();
    let first = command(fixture.env(), &["chat-bot", "--fresh-install"]).await;
    assert_eq!(
        (first.code, first.stdout.as_str(), first.stderr.as_str()),
        (0, "", "")
    );
    let second = command(fixture.env(), &["chat-bot", "-fresh-install"]).await;
    assert_eq!(second.code, 1);
    assert!(
        second.stderr.contains("record fresh state origin"),
        "{}",
        second.stderr
    );
    let db = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    let origin = statedb::read_origin(&db).await.expect("read origin");
    db.close().await.expect("close state");
    assert_eq!(
        (origin.disposition.as_str(), origin.source_target_id),
        ("fresh", None)
    );
}

#[tokio::test]
async fn fresh_install_hides_configuration_detail() {
    let mut fixture = Fixture::new();
    fixture.set("IRIS_WEBHOOK_TOKEN", "");
    let outcome = command(fixture.env(), &["chat-bot", "--fresh-install"]).await;
    assert_eq!(outcome.code, 1);
    assert!(
        outcome.stderr.contains("\"msg\":\"app_run_failed\""),
        "{}",
        outcome.stderr
    );
    assert!(
        outcome
            .stderr
            .contains("load config: fresh install configuration rejected"),
        "{}",
        outcome.stderr
    );
    assert!(
        !outcome.stderr.contains("IRIS_WEBHOOK_TOKEN"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn resolve_dead_attaches_beside_a_running_bot() {
    let fixture = Fixture::new();
    let running = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    let invalid = command(
        fixture.env(),
        &[
            "chat-bot",
            "resolve-webhook-inbox-dead",
            "-ids",
            "1,x",
            "-operator",
            "kapu",
        ],
    )
    .await;
    assert_eq!(invalid.code, 2, "{}", invalid.stderr);
    assert!(
        invalid
            .stderr
            .contains("invalid dead resolution id \\\"x\\\": invalid digit found in string"),
        "{}",
        invalid.stderr
    );
    let missing = command(
        fixture.env(),
        &[
            "chat-bot",
            "resolve-webhook-inbox-dead",
            "-ids=999999",
            "-operator=c1",
        ],
    )
    .await;
    assert_eq!(missing.code, 1, "{}", missing.stderr);
    assert!(
        missing
            .stderr
            .contains("dead resolution requires every inbox row to exist"),
        "{}",
        missing.stderr
    );
    assert_eq!(missing.stdout, "");
    running.close().await.expect("close state");
}

#[tokio::test]
async fn resolve_dead_requires_ids_and_rejects_stray_arguments() {
    let fixture = Fixture::new();
    let without = command(fixture.env(), &["chat-bot", "resolve-webhook-inbox-dead"]).await;
    assert_eq!(without.code, 2);
    assert!(
        without.stderr.contains("dead resolution requires --ids"),
        "{}",
        without.stderr
    );
    let stray = command(
        fixture.env(),
        &["chat-bot", "resolve-webhook-inbox-dead", "-ids=1", "extra"],
    )
    .await;
    assert_eq!(stray.code, 2);
    assert!(
        stray
            .stderr
            .starts_with("Usage: resolve-webhook-inbox-dead\n"),
        "{}",
        stray.stderr
    );
}

const IDENTITY_SUMMARY: &str = r#"{
  "contractVersion": 1,
  "service": "chatbotrs",
  "role": "bot",
  "profileId": "chatbotrs-test",
  "profileHash": "f130ca9ba38b8fb7befe10cbb8c135d7dd1869747ecd0153c09b4a1ef63648de",
  "workers": [
    "command",
    "compaction",
    "draw",
    "summary",
    "webhook_inbox"
  ]
}
"#;

#[tokio::test]
async fn check_worker_profile_prints_the_identity_summary() {
    let fixture = Fixture::new();
    let outcome = command(fixture.env(), &["chat-bot", "--check-worker-profile"]).await;
    assert_eq!(
        (
            outcome.code,
            outcome.stdout.as_str(),
            outcome.stderr.as_str()
        ),
        (0, IDENTITY_SUMMARY, "")
    );
}

#[tokio::test]
async fn main_flags_follow_the_command_line_contract() {
    let fixture = Fixture::new();
    let help = command(fixture.env(), &["chat-bot", "-h"]).await;
    assert_eq!((help.code, help.stderr.clone()), (0, main_usage()));
    let both = command(
        fixture.env(),
        &["chat-bot", "--check-worker-profile", "--fresh-install"],
    )
    .await;
    assert_eq!((both.code, both.stderr.clone()), (2, main_usage()));
    let unknown = command(fixture.env(), &["chat-bot", "--nope"]).await;
    assert_eq!(unknown.code, 2);
    assert_eq!(
        unknown.stderr,
        format!("unknown flag: --nope\n{}", main_usage())
    );
    let subcommand_help = command(fixture.env(), &["chat-bot", "probe-ready-runtime", "-h"]).await;
    assert_eq!(
        (subcommand_help.code, subcommand_help.stderr.as_str()),
        (2, "Usage: probe-ready-runtime\n")
    );
}

#[tokio::test]
async fn serve_reports_configuration_failure_before_any_boot_step() {
    let mut fixture = Fixture::new();
    fixture.set("STATE_DB_PATH", "");
    let outcome = command(fixture.env(), &["chat-bot"]).await;
    assert_eq!(outcome.code, 1);
    assert!(
        outcome.stderr.contains("load config: "),
        "{}",
        outcome.stderr
    );
    assert!(
        outcome.stderr.contains("STATE_DB_PATH is required"),
        "{}",
        outcome.stderr
    );
}

#[test]
fn id_lists_keep_only_the_ids_that_decide_the_outcome() {
    let many = "7,".repeat(1_000_000) + "7";
    let started = std::time::Instant::now();
    assert_eq!(parse_ids(&many), Ok(vec![7; DECISIVE_IDS]));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let late_typo = "1,".repeat(100_000) + "x";
    assert_eq!(
        parse_ids(&late_typo).map_err(|error| error.to_string()),
        Err("invalid dead resolution id \"x\": invalid digit found in string".to_owned())
    );
}

#[tokio::test]
async fn oversized_id_lists_are_rejected_by_the_resolution_limit() {
    let fixture = Fixture::new();
    let running = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    let ids = format!(
        "-ids={}",
        (1..=1000)
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    let outcome = command(
        fixture.env(),
        &[
            "chat-bot",
            "resolve-webhook-inbox-dead",
            &ids,
            "-operator=c1",
        ],
    )
    .await;
    assert_eq!(outcome.code, 1, "{}", outcome.stderr);
    assert!(
        outcome
            .stderr
            .contains("dead resolution requires 1..8 positive IDs"),
        "{}",
        outcome.stderr
    );
    running.close().await.expect("close state");
}

#[tokio::test]
async fn sync_emoticons_imports_idempotently_with_migrate_and_attached_modes() {
    let fixture = Fixture::new();
    let source = tempfile::tempdir().expect("source dir");
    chatbot_emoticon::fixture::sample_pack().write(source.path());
    let dir_arg = format!("-dir={}", source.path().display());

    let missing_dir = command(fixture.env(), &["chat-bot", "sync-emoticons"]).await;
    assert_eq!(missing_dir.code, 2);

    let missing_db = command(
        fixture.env(),
        &["chat-bot", "sync-emoticons", &dir_arg, "-migrate"],
    )
    .await;
    assert_eq!(missing_db.code, 1);
    assert!(!std::path::Path::new(&fixture.state_db_path()).exists());

    let fresh = command(fixture.env(), &["chat-bot", "--fresh-install"]).await;
    assert_eq!(fresh.code, 0, "{}", fresh.stderr);

    let first = command(
        fixture.env(),
        &["chat-bot", "sync-emoticons", &dir_arg, "-migrate"],
    )
    .await;
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(
        first.stdout.contains("\"status\": \"updated\""),
        "{}",
        first.stdout
    );
    assert!(first.stdout.contains("\"revision\": 1"), "{}", first.stdout);

    let running = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    let second = command(
        fixture.env(),
        &["chat-bot", "sync-emoticons", &dir_arg, "-pack=packcon"],
    )
    .await;
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert!(
        second.stdout.contains("\"status\": \"unchanged\""),
        "{}",
        second.stdout
    );
    running.close().await.expect("close state");
}

async fn with_output(
    fixture: &Fixture,
    args: &[&str],
    stdout: &mut (dyn std::io::Write + Send),
) -> (u8, String) {
    let mut stderr = Vec::new();
    let invocation = Invocation {
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        environment: Environment::Fixed(fixture.env()),
        stdout,
        stderr: &mut stderr,
        shutdown: CancellationToken::new(),
        logging: Logging::Inherit,
    };
    let code = execute(invocation, Production).await;
    (code, String::from_utf8(stderr).expect("utf-8 stderr"))
}

#[tokio::test]
async fn help_requires_a_flushed_usage_message() {
    let fixture = Fixture::new();
    let mut stderr = BufWriter::new(&mut [][..]);
    let invocation = Invocation {
        args: vec!["chat-bot".to_owned(), "--help".to_owned()],
        environment: Environment::Fixed(fixture.env()),
        stdout: &mut std::io::sink(),
        stderr: &mut stderr,
        shutdown: CancellationToken::new(),
        logging: Logging::Inherit,
    };
    assert_eq!(execute(invocation, Production).await, 1);
}

#[tokio::test]
async fn profile_check_requires_a_complete_flushed_report() {
    let fixture = Fixture::new();
    let args = ["chat-bot", "--check-worker-profile"];
    let (code, error) = with_output(&fixture, &args, &mut Cursor::new([0_u8; 3])).await;
    assert_eq!(code, 1, "{error}");
    assert!(error.contains("write worker profile"), "{error}");
    let mut buffered = BufWriter::new(&mut [][..]);
    let (code, error) = with_output(&fixture, &args, &mut buffered).await;
    assert_eq!(code, 1, "{error}");
    assert!(error.contains("write worker profile"), "{error}");
}

const REVIEW_ROW: &str = "INSERT INTO iris_webhook_inbox
        (scope, id, message_id, ordering_key, payload, status, attempts, terminal_at,
         terminal_reason, available_at, created_at, updated_at)
     VALUES ('chatbotrs', 11, 'case', 'room', '{}', 'manual_review', 1, 10,
             'outcome_unknown', 1, 1, 10);
     INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, last_error)
     VALUES (11, 'outcome_unknown');";

#[tokio::test]
async fn resolve_dead_closes_a_row_without_an_outbox_only_with_the_switch() {
    let fixture = Fixture::new();
    let db = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    db.write(WriteOptions::default(), |tx| tx.execute_batch(REVIEW_ROW))
        .await
        .expect("seed manual review");
    let args = [
        "chat-bot",
        "resolve-webhook-inbox-dead",
        "-ids=11",
        "-operator=fixture",
        "--allow-missing-outbox",
    ];
    let refused = command(fixture.env(), &args[..4]).await;
    assert_eq!((refused.code, refused.stdout.as_str()), (1, ""));
    assert!(
        refused.stderr.contains(
            "dead resolution requires a reply outbox for every inbox row unless --allow-missing-outbox is given"
        ),
        "{}",
        refused.stderr
    );
    for newly_resolved_rows in [1, 0] {
        let closed = command(fixture.env(), &args).await;
        assert_eq!(closed.code, 0, "{}", closed.stderr);
        assert_eq!(
            closed.stdout,
            format!(
                "dead resolution checked: target_rows=1, newly_resolved_rows={newly_resolved_rows}, newly_blocked_rows=0, rows_without_outbox=1\n"
            )
        );
    }
    db.close().await.expect("close state");
}

#[tokio::test]
async fn resolution_output_failure_reports_the_commit_and_allows_an_idempotent_check() {
    let fixture = Fixture::new();
    let db = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    db.write(WriteOptions::default(), |tx| {
        tx.execute_batch(REVIEW_ROW)?;
        tx.execute_batch(
            "INSERT INTO question_reply_outbox
                (canonical_message_id, user_id, room_id, thread_id, thread_scope,
                 client_request_id, reply_text, storage_text, input_tokens, output_tokens,
                 total_tokens, cached_input_tokens, reasoning_output_tokens, model, created_at)
             VALUES ('case', 'u', 'r', '', 0, 'request', 'retained text', 'original', 1, 2,
                     3, 0, 0, 'model', 2);",
        )
    })
    .await
    .expect("seed manual review");
    let args = [
        "chat-bot",
        "resolve-webhook-inbox-dead",
        "-ids=11",
        "-operator=fixture",
    ];
    let (code, error) = with_output(&fixture, &args, &mut Cursor::new([])).await;
    assert_eq!(code, 1, "{error}");
    assert!(error.contains("dead resolution committed"), "{error}");
    assert!(error.contains("write resolution report"), "{error}");
    assert!(!error.contains("retained text"), "{error}");
    let mut buffered = BufWriter::new(&mut [][..]);
    let (code, error) = with_output(&fixture, &args, &mut buffered).await;
    assert_eq!(code, 1, "{error}");
    assert!(error.contains("dead resolution committed"), "{error}");
    let check = command(fixture.env(), &args).await;
    assert_eq!(check.code, 0, "{}", check.stderr);
    assert_eq!(
        check.stdout,
        "dead resolution checked: target_rows=1, newly_resolved_rows=0, newly_blocked_rows=0, rows_without_outbox=0\n"
    );
    db.close().await.expect("close state");
}

#[tokio::test]
async fn sync_emoticons_reports_a_state_path_that_cannot_be_inspected() {
    let mut fixture = Fixture::new();
    let source = tempfile::tempdir().expect("source dir");
    chatbot_emoticon::fixture::sample_pack().write(source.path());
    let dir_arg = format!("-dir={}", source.path().display());
    let below_a_file = format!("{}/chatbot.db", fixture.file("plain", ""));
    fixture.set("STATE_DB_PATH", &below_a_file);

    let outcome = command(
        fixture.env(),
        &["chat-bot", "sync-emoticons", &dir_arg, "-migrate"],
    )
    .await;

    assert_eq!(outcome.code, 1);
    assert!(
        outcome.stderr.contains("inspect state database"),
        "{}",
        outcome.stderr
    );
}

#[tokio::test]
async fn pack_sync_flush_failure_keeps_the_committed_revision() {
    let fixture = Fixture::new();
    let source = tempfile::tempdir().expect("temporary directory");
    chatbot_emoticon::fixture::sample_pack().write(source.path());
    let dir = format!("-dir={}", source.path().display());
    let db = statedb::open(fixture.state_db_path().into())
        .await
        .expect("open state");
    let args = ["chat-bot", "sync-emoticons", &dir];
    let mut buffered = BufWriter::new(&mut [][..]);
    let (code, error) = with_output(&fixture, &args, &mut buffered).await;
    assert_eq!(code, 1, "{error}");
    assert!(error.contains("write sync summary"), "{error}");
    let check = command(fixture.env(), &args).await;
    assert_eq!(check.code, 0, "{}", check.stderr);
    assert!(check.stdout.contains("\"status\": \"unchanged\""));
    assert!(check.stdout.contains("\"revision\": 1"));
    db.close().await.expect("close state");
}
