use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use chatbot_state::storage::statedb::{migrations, options};
use envutil::Env;
use sqlitedb::{Db, DbPath, WriteOptions};

use super::support::{Fixture, Outcome, command};

const ORIGIN: &str = "INSERT INTO chatbot_state_origin (singleton,disposition,source_target_id,recorded_at,counts) VALUES (1,'imported','fixture',?1,'{}')";
const INBOX: &str = "INSERT INTO iris_webhook_inbox(scope,message_id,ordering_key,payload,status,attempts,available_at,created_at,updated_at) VALUES('chatbotrs','fixture','key','{}','pending',1,1,1,1)";

async fn seed(backup: &Path, origin: bool, pending: bool) {
    fs::set_permissions(
        backup.parent().expect("parent"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("private fixture");
    let db = Db::open(DbPath::try_from(backup).expect("path"), options())
        .await
        .expect("old database");
    db.migrate(&migrations()[..7]).await.expect("0007");
    db.write(WriteOptions::default(), move |tx| {
        if origin {
            tx.execute(ORIGIN, [1])?;
        }
        tx.execute_batch(INBOX)?;
        if !pending {
            tx.execute_batch("UPDATE iris_webhook_inbox SET status='completed', terminal_at=2")?;
        }
        Ok::<_, sqlitedb::rusqlite::Error>(())
    })
    .await
    .expect("seed");
    db.close().await.expect("close");
}

async fn run(backup: &Path, work: &Path) -> Outcome {
    let live = backup.parent().expect("parent").join("state/chatbot.db");
    command(
        Env::from_pairs([("STATE_DB_PATH", live.to_str().expect("path"))]),
        &[
            "chat-bot",
            "verify-state-backup",
            "--backup",
            backup.to_str().expect("backup"),
            "--work-dir",
            work.to_str().expect("directory"),
            "--expect-migrations",
            "7",
        ],
    )
    .await
}

#[tokio::test]
async fn offline_verification_upgrades_and_reopens_only_the_private_copy() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let backup = root.join("backup.db");
    let work = root.join("run");
    seed(&backup, true, false).await;
    let original = fs::read(&backup).expect("before");
    let result = run(&backup, &work).await;
    assert_eq!(result.code, 0, "{}", result.stderr);
    assert_eq!(
        result.stdout,
        "{\"before\":7,\"after\":15,\"integrity\":\"ok\",\"reopened\":true}\n"
    );
    let restored = work.join("chatbotrs-state.db");
    for (path, mode) in [(&work, 0o700), (&restored, 0o600)] {
        assert_eq!(
            fs::metadata(path).expect("stat").permissions().mode() & 0o777,
            mode
        );
    }
    let upgraded = fs::read(&restored).expect("upgraded");
    assert_ne!(upgraded, original);
    let rejected = run(&restored, &root.join("wrong-version")).await;
    assert_eq!(rejected.code, 1);
    assert!(
        rejected
            .stderr
            .contains("unexpected starting migration count"),
        "{}",
        rejected.stderr
    );
    assert_eq!(run(&backup, &work).await.code, 1);
    assert_eq!(fs::read(&restored).expect("not replaced"), upgraded);
    assert_eq!(fs::read(&backup).expect("unchanged"), original);
    assert!(!Path::new(&fixture.state_db_path()).exists());
}

#[tokio::test]
async fn missing_origin_and_in_flight_work_fail_before_any_migration() {
    for (origin, pending, reason) in [(false, false, "origin"), (true, true, "pending")] {
        let dir = tempfile::tempdir().expect("tempdir");
        let backup = dir.path().join("private.db");
        let work = dir.path().join("run");
        seed(&backup, origin, pending).await;
        let original = fs::read(&backup).expect("before");
        let result = run(&backup, &work).await;
        assert_eq!(result.code, 1);
        assert!(result.stderr.contains(reason), "{}", result.stderr);
        assert_eq!(result.stdout, "");
        assert!(!result.stderr.contains("private.db"));
        assert_eq!(
            fs::read(work.join("chatbotrs-state.db")).expect("not upgraded"),
            original
        );
        assert_eq!(fs::read(backup).expect("source"), original);
    }
}

#[tokio::test]
async fn a_backup_with_unconverted_draw_images_names_the_release_that_converts_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("private fixture");
    let backup = dir.path().join("backup.db");
    let db = Db::open(DbPath::try_from(backup.as_path()).expect("path"), options())
        .await
        .expect("old database");
    db.migrate(&migrations()[..3]).await.expect("0003");
    db.close().await.expect("close");
    let original = fs::read(&backup).expect("before");

    let result = run(&backup, &dir.path().join("run")).await;

    assert_eq!(result.code, 1);
    assert!(
        result.stderr.contains("ChatBotRs 1.0.63"),
        "{}",
        result.stderr
    );
    assert_eq!(fs::read(&backup).expect("source"), original);
}

#[tokio::test]
async fn refuse_ambiguous_paths_and_databases_with_sidecars() {
    let f = Fixture::new();
    let root = f.directory.path();
    let work = root.join("target");
    let backup = root.join("backup");
    assert_eq!(
        command(f.env(), &["chat-bot", "verify-state-backup"])
            .await
            .code,
        2
    );
    assert_eq!(run(&backup, &work).await.code, 1);
    seed(&backup, true, false).await;
    let relative = run(&backup, Path::new("relative-restore")).await;
    assert!(relative.stderr.contains("absolute work directory"));
    let link = root.join("link");
    symlink(&backup, &link).expect("link");
    assert_eq!(run(&link, &work).await.code, 1);
    let hard = root.join("hard");
    fs::hard_link(&backup, &hard).expect("hard link");
    assert_eq!(run(&hard, &work).await.code, 1);
    fs::remove_file(hard).expect("unlink");
    for name in ["backup-shm", "backup-wal", "backup-journal"] {
        let sidecar = f.file(name, "fixture");
        assert_eq!(run(&backup, &work).await.code, 1);
        fs::remove_file(sidecar).expect("remove fixture");
    }
    assert!(!work.exists());
}

#[tokio::test]
async fn reject_drift_broken_references_and_owned_work_without_touching_input() {
    for (change, reason) in [
        (
            "UPDATE sqlitedb_migrations SET sha256=zeroblob(32)",
            "migration",
        ),
        (
            "PRAGMA foreign_keys=OFF; INSERT INTO chatbot_webhook_inbox_metadata(inbox_id, retry_scheduled) VALUES (99,0)",
            "integrity",
        ),
        (
            "UPDATE iris_webhook_inbox SET status='processing', terminal_at=NULL,claim_token='worker',lease_until=9",
            "processing",
        ),
    ] {
        let dir = tempfile::tempdir().expect("dir");
        let backup = dir.path().join("backup.db ");
        seed(&backup, true, false).await;
        let connection = sqlitedb::rusqlite::Connection::open(&backup).expect("open fixture");
        connection.execute_batch(change).expect("fixture");
        connection.close().expect("close");
        let before = fs::read(&backup).expect("before");
        let result = run(&backup, &dir.path().join("restore")).await;
        assert_eq!(result.code, 1);
        assert!(result.stderr.contains(reason), "{}", result.stderr);
        assert_eq!(fs::read(&backup).expect("after"), before);
    }
}
