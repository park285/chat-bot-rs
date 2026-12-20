use chatbot_session::messages::Catalog;
use serde_json::Value;

use super::super::Assets;
use super::support::{Fixture, Outcome, command};

async fn invoke(fixture: &Fixture, args: &[&str]) -> Outcome {
    let mut full = vec!["chat-bot", "templates"];
    full.extend_from_slice(args);
    command(fixture.env(), &full).await
}

async fn ok(fixture: &Fixture, args: &[&str]) -> Value {
    let result = invoke(fixture, args).await;
    assert_eq!(result.code, 0, "{}", result.stderr);
    serde_json::from_str(&result.stdout).unwrap()
}

#[tokio::test]
async fn templates_are_installed_once_and_runtime_never_substitutes_yaml_for_sqlite() {
    let mut fixture = Fixture::new();
    let path = fixture.directory.path().join("state/templates.db");
    let config = fixture.load().unwrap();
    assert!(Assets::load(&config).await.is_err());
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert!(!path.exists());
    assert_eq!(invoke(&fixture, &["init"]).await.code, 0);
    assert_eq!(ok(&fixture, &["check"]).await["generation"], 1);
    assert_eq!(invoke(&fixture, &["init"]).await.code, 1);
    fixture.set("MESSAGES_PATH", "/missing/source.yml");
    assert_eq!(ok(&fixture, &["status"]).await["stored_generation"], 1);
    let config = fixture.load().unwrap();
    let booted = Assets::load(&config).await.unwrap();
    assert!(
        booted
            .messages
            .get("bot.thread.disabled", &[])
            .contains("루트")
    );
    assert!(!config.state_db_path.exists());
    std::fs::write(&path, b"not a database").unwrap();
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert_eq!(std::fs::read(&path).unwrap(), b"not a database");
    assert!(Assets::load(&config).await.is_err());
}

#[tokio::test]
async fn inspection_requires_owner_writable_templates_and_rejects_storage_links() {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut fixture = Fixture::new();
    fixture.init_messages().await;
    let private = fixture.directory.path().join("state");
    let path = private.join("templates.db");
    for (item, mode, restore) in [
        (path.with_added_extension("lock"), 0o400, 0o600),
        (path.clone(), 0o400, 0o600),
        (private.clone(), 0o500, 0o700),
    ] {
        fs::set_permissions(&item, fs::Permissions::from_mode(mode)).unwrap();
        assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
        fs::set_permissions(&item, fs::Permissions::from_mode(restore)).unwrap();
    }
    assert_eq!(ok(&fixture, &["check"]).await["generation"], 1);
    let state = private.join("alias.db");
    let wal = private.join("templates.db-wal");
    symlink(&wal, &state).unwrap();
    fixture.set("STATE_DB_PATH", state.to_str().unwrap());
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert_ne!(
        command(fixture.env(), &["chat-bot", "--fresh-install"])
            .await
            .code,
        0
    );
    assert!(!wal.exists());
}

#[tokio::test]
async fn preflight_is_read_only_and_refuses_active_writers_and_migration_drift() {
    use chatbot_session::messages;
    use sqlitedb::rusqlite::Connection;
    use std::fs;
    use templates_sqlite::SqliteStore;
    let mut fixture = Fixture::new();
    let path = fixture.directory.path().join("state #?/templates.db");
    fixture.set(
        "STATE_DB_PATH",
        path.with_file_name("chatbot.db").to_str().unwrap(),
    );
    fixture.init_messages().await;
    assert_eq!(ok(&fixture, &["check"]).await["generation"], 1);
    let store = SqliteStore::open(&path, messages::contract().unwrap())
        .await
        .unwrap();
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    store.close().await.unwrap();
    let orphan = path.with_file_name("templates.db-wal");
    fs::write(&orphan, b"recovery required").unwrap();
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert_eq!(fs::read(&orphan).unwrap(), b"recovery required");
    fs::remove_file(orphan).unwrap();
    assert_eq!(ok(&fixture, &["check"]).await["generation"], 1);
    for sql in [
        "INSERT INTO sqlitedb_migrations VALUES (3,'0003_new.sql',zeroblob(32),1)",
        "DELETE FROM sqlitedb_migrations WHERE version=3; UPDATE sqlitedb_migrations SET sha256=zeroblob(32) WHERE version=1",
    ] {
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&path).unwrap();
        assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!path.with_file_name("templates.db-wal").exists());
    }
}

#[tokio::test]
async fn the_first_published_summary_notices_survive_edits_and_legacy_omissions() {
    use chatbot_platform::digest::sha256;
    for omit_pending in [false, true] {
        let mut fixture = Fixture::new();
        let source = include_str!("../../../../configs/messages.ko.yml");
        let line = source
            .lines()
            .find(|s| s.contains("delivery_pending:"))
            .unwrap();
        let yaml = source.replace(
            line,
            if omit_pending {
                ""
            } else {
                "    delivery_pending: '초기 보류'"
            },
        );
        let path = fixture.file("legacy.yml", &yaml);
        fixture.set("MESSAGES_PATH", &path);
        fixture.init_messages().await;
        let db = fixture.directory.path().join("state/templates.db");
        let first = Catalog::open(&db).await.unwrap();
        let key = if omit_pending {
            "bot.errors.generation_failed"
        } else {
            "bot.chat_summary.delivery_pending"
        };
        let expected = ["bot.chat_summary.progress", "bot.chat_summary.empty", key]
            .map(|name| sha256(first.get(name, &[]).trim().as_bytes()));
        let file = fixture.file("progress", "새 진행");
        ok(
            &fixture,
            &[
                "set",
                "1",
                "progress",
                "tester",
                "notice",
                "bot.chat_summary.progress",
                &file,
            ],
        )
        .await;
        let second = Catalog::open(&db).await.unwrap();
        assert_eq!(second.get("bot.chat_summary.progress", &[]), "새 진행");
        assert_eq!(second.initial_summary_notices(), Some(expected));
        assert_eq!(ok(&fixture, &["check"]).await["generation"], 2);
    }
}

async fn publish_unreachable_room(db: &std::path::Path) {
    use chatbot_session::messages;
    use templates::{Entry, Key, Scope};
    use templates_sqlite::{Operation, SqliteStore};
    let store = SqliteStore::open(db, messages::contract().unwrap())
        .await
        .unwrap();
    let mut bundle = store.bundle_at(1).await.unwrap();
    bundle.id = "external".into();
    bundle.entries.push(Entry {
        key: Key::new("bot.thread.disabled", "ko", "plain"),
        scope: Scope::Room(" 81".into()),
        body: "방 문구".into(),
    });
    store
        .publish(
            Operation {
                id: "external".into(),
                actor: "tester".into(),
                reason: "scope".into(),
                expected_generation: 1,
            },
            bundle,
        )
        .await
        .unwrap();
    store.close().await.unwrap();
}

#[tokio::test]
async fn preflight_and_runtime_agree_on_invalid_publications_and_lost_history() {
    let fixture = Fixture::new();
    fixture.init_messages().await;
    let db = fixture.directory.path().join("state/templates.db");
    publish_unreachable_room(&db).await;
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert_ne!(invoke(&fixture, &["status"]).await.code, 0);
    assert!(Catalog::open(&db).await.is_err());
    ok(
        &fixture,
        &["rollback", "2", "undo", "tester", "recover", "1"],
    )
    .await;
    assert_ne!(
        invoke(
            &fixture,
            &["rollback", "3", "invalid", "tester", "undo", "2"]
        )
        .await
        .code,
        0
    );
    assert_eq!(ok(&fixture, &["check"]).await["generation"], 3);
    sqlitedb::rusqlite::Connection::open(&db).unwrap().execute_batch(
        "DROP TRIGGER template_publication_no_delete; DELETE FROM template_publication WHERE generation=1;"
    ).unwrap();
    assert_ne!(invoke(&fixture, &["check"]).await.code, 0);
    assert!(Catalog::open(&db).await.is_err());
}

#[tokio::test]
async fn edits_are_fenced_repeatable_and_only_replace_the_intended_room() {
    let fixture = Fixture::new();
    fixture.init_messages().await;
    let path = fixture.directory.path().join("state/templates.db");
    let key = "bot.thread.disabled";
    let original = Catalog::open(&path).await.unwrap();
    let file = fixture.file("global", "전체");
    let set = ["set", "1", "change", "tester", "update", key, &file];
    let receipt = ok(&fixture, &set).await;
    assert_eq!(receipt["generation"], 2);
    assert_eq!(ok(&fixture, &set).await, receipt);
    assert_eq!(ok(&fixture, &["operation", "change"]).await, receipt);
    let room = fixture.file("room", "우리방");
    for padded in [" 81", "81 ", " ", ""] {
        let invalid = ["set", "2", "padded", "tester", "room", key, &room, padded];
        assert_ne!(invoke(&fixture, &invalid).await.code, 0);
    }
    for (base, id) in [("1", "stale"), ("2", "change")] {
        let invalid = ["set", base, id, "tester", "conflict", key, &room, "81"];
        assert_eq!(invoke(&fixture, &invalid).await.code, 1);
    }
    let scoped = ["set", "2", "scoped", "tester", "room", key, &room, "81"];
    assert_eq!(ok(&fixture, &scoped).await["generation"], 3);
    let updated = Catalog::open(&path).await.unwrap();
    assert_eq!(updated.get_in("81", key, &[]), "우리방");
    assert_eq!(updated.get_in("82", key, &[]), "전체");
    assert_ne!(original.get_in("81", key, &[]), "우리방");
    let rollback = ["rollback", "3", "undo", "tester", "undo", "1"];
    assert_eq!(ok(&fixture, &rollback).await["generation"], 4);
    assert_eq!(Catalog::open(&path).await.unwrap(), original);
    assert_eq!(updated.get_in("81", key, &[]), "우리방");
}

#[tokio::test]
async fn rejected_edits_leave_the_active_publication_untouched() {
    let fixture = Fixture::new();
    fixture.init_messages().await;
    for (key, bad) in [
        ("bot.unknown", "new"),
        ("bot.thread.disabled", " "),
        ("bot.session.pin_done", "{Other}"),
        ("bot.session.pin_done", "순번 누락"),
        ("bot.thread.disabled", "{not_closed"),
    ] {
        let file = fixture.file("bad", bad);
        let args = ["set", "1", "bad", "tester", "invalid", key, &file];
        assert_eq!(invoke(&fixture, &args).await.code, 1);
        assert!(ok(&fixture, &["operation", "bad"]).await.is_null());
    }
    assert_eq!(ok(&fixture, &["status"]).await["stored_generation"], 1);
}

#[tokio::test]
async fn invalid_template_subcommand_arguments_fail_before_opening_database() {
    use chatbot_session::messages;
    use templates_sqlite::SqliteStore;
    let fixture = Fixture::new();
    fixture.init_messages().await;
    let db = fixture.directory.path().join("state/templates.db");
    let store = SqliteStore::open(&db, messages::contract().unwrap())
        .await
        .unwrap();
    for bad in [
        &["--help"][..],
        &["status", "unexpected"][..],
        &["operation"][..],
        &["rollback", "1", "op", "actor", "reason", "bad"][..],
    ] {
        let outcome = invoke(&fixture, bad).await;
        assert_ne!(outcome.code, 0);
        assert!(!outcome.stderr.contains("InUse"));
    }
    store.close().await.unwrap();
}
