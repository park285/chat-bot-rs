use std::path::{Path, PathBuf};

use chatbot_emoticon::import::discover_packs;
use chatbot_emoticon::{SyncReport, sync_dir};
use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::statedb;
use serde::Serialize;

use super::flags::{Kind, Spec};
use super::report;
use super::{invocation::Invocation, shutdown::finish_state};

pub(super) const COMMAND: &str = "sync-emoticons";

pub(super) const FLAGS: &[Spec] = &[
    Spec {
        name: "dir",
        kind: Kind::Text,
        usage: "이모티콘 팩 디렉터리가 있는 상위 경로",
    },
    Spec {
        name: "pack",
        kind: Kind::Text,
        usage: "특정 팩 하나만 동기화할 때 지정할 팩 이름(비우면 전체)",
    },
    Spec {
        name: "migrate",
        kind: Kind::Switch,
        usage: "writer가 중지된 상태에서 마이그레이션을 포함해 기존 상태 DB를 열고 동기화",
    },
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    packs: Vec<SyncReport>,
}

pub(super) async fn run(args: &[String], invocation: &mut Invocation<'_>) -> u8 {
    let Some(parsed) = invocation.subcommand(COMMAND, FLAGS, args) else {
        return 2;
    };
    let dir = parsed.text("dir").trim();
    if dir.is_empty() {
        report::stage_text(
            invocation.stderr,
            "sync emoticons",
            "sync-emoticons requires -dir",
        );
        return 2;
    }
    let only_pack = (!parsed.text("pack").trim().is_empty()).then(|| parsed.text("pack").trim());
    let migrate = parsed.switch("migrate");
    let db_path = invocation.state_path();
    let result = execute_sync(db_path, Path::new(dir), only_pack, migrate).await;
    match result {
        Ok(packs) => write_summary(invocation, packs),
        Err(error) => {
            report::stage_text(invocation.stderr, "sync emoticons", &error);
            1
        }
    }
}

async fn execute_sync(
    db_path: PathBuf,
    dir: &Path,
    only_pack: Option<&str>,
    migrate: bool,
) -> Result<Vec<SyncReport>, String> {
    discover_packs(dir, only_pack).map_err(|error| Chain(&error).to_string())?;
    if migrate {
        sync_with_owner(db_path, dir, only_pack).await
    } else {
        sync_attached(db_path, dir, only_pack).await
    }
}

async fn sync_with_owner(
    db_path: PathBuf,
    dir: &Path,
    only_pack: Option<&str>,
) -> Result<Vec<SyncReport>, String> {
    let present = match std::fs::metadata(&db_path) {
        Ok(metadata) => metadata.is_file(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(format!(
                "inspect state database {}: {error}",
                db_path.display()
            ));
        }
    };
    if !present {
        return Err(format!(
            "state database does not exist: {}; run --fresh-install first",
            db_path.display()
        ));
    }
    let db = statedb::open(db_path)
        .await
        .map_err(|error| format!("open state database: {error}", error = Chain(&error)))?;
    let outcome = match statedb::read_origin(&db).await {
        Ok(_) => sync_dir(&db, dir, only_pack)
            .await
            .map_err(|error| Chain(&error).to_string()),
        Err(error) => Err(Chain(&error).to_string()),
    };
    finish_state(db, outcome).await
}

async fn sync_attached(
    db_path: PathBuf,
    dir: &Path,
    only_pack: Option<&str>,
) -> Result<Vec<SyncReport>, String> {
    let db = statedb::attach(db_path)
        .await
        .map_err(|error| format!("attach state database: {error}", error = Chain(&error)))?;
    let outcome = sync_dir(&db, dir, only_pack)
        .await
        .map_err(|error| Chain(&error).to_string());
    finish_state(db, outcome).await
}

fn write_summary(invocation: &mut Invocation<'_>, packs: Vec<SyncReport>) -> u8 {
    match serde_json::to_vec_pretty(&Summary { packs }) {
        Ok(mut encoded) => {
            encoded.push(b'\n');
            invocation.write_report("emoticon sync completed, write sync summary", &encoded, 0)
        }
        Err(error) => {
            report::stage(invocation.stderr, "encode sync summary", &error);
            1
        }
    }
}
