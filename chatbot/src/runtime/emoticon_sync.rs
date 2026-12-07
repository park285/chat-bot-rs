use std::path::{Path, PathBuf};

use serde::Serialize;

use super::cli::Invocation;
use super::flags::{FlagSet, Kind, Spec};
use super::report;
use crate::bot::emoticon::import::discover_packs;
use crate::bot::emoticon::{SyncReport, sync_dir};
use crate::platform::errorchain::Chain;
use crate::storage::statedb::StateDb;

pub(super) const COMMAND: &str = "sync-emoticons";
const STATE_DB_PATH: &str = "STATE_DB_PATH";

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
    let set = FlagSet {
        name: COMMAND,
        specs: FLAGS,
    };
    let parsed = match set.parse(args) {
        Ok(parsed) if parsed.rest.is_empty() => parsed,
        Ok(_) => {
            let _ = invocation.stderr.write_all(set.usage().as_bytes());
            return 2;
        }
        Err(rejection) => {
            let _ = invocation
                .stderr
                .write_all(set.report(&rejection).as_bytes());
            return 2;
        }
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
    let db_path = invocation
        .environment
        .plain()
        .path(STATE_DB_PATH)
        .unwrap_or_default();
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
    if !db_path.is_file() {
        return Err(format!(
            "state database does not exist: {}; run --fresh-install first",
            db_path.display()
        ));
    }
    let db = StateDb::open(db_path)
        .await
        .map_err(|error| format!("open state database: {error}", error = Chain(&error)))?;
    let outcome = match db.read_origin().await {
        Ok(_) => sync_dir(&db, dir, only_pack)
            .await
            .map_err(|error| Chain(&error).to_string()),
        Err(error) => Err(Chain(&error).to_string()),
    };
    let closed = db.close().await.map_err(|error| Chain(&error).to_string());
    join(outcome, closed)
}

async fn sync_attached(
    db_path: PathBuf,
    dir: &Path,
    only_pack: Option<&str>,
) -> Result<Vec<SyncReport>, String> {
    let db = StateDb::attach(db_path)
        .await
        .map_err(|error| format!("attach state database: {error}", error = Chain(&error)))?;
    let outcome = sync_dir(&db, dir, only_pack)
        .await
        .map_err(|error| Chain(&error).to_string());
    let closed = db.close().await.map_err(|error| Chain(&error).to_string());
    join(outcome, closed)
}

fn write_summary(invocation: &mut Invocation<'_>, packs: Vec<SyncReport>) -> u8 {
    match serde_json::to_vec_pretty(&Summary { packs }) {
        Ok(mut encoded) => {
            encoded.push(b'\n');
            if let Err(error) = invocation.stdout.write_all(&encoded) {
                report::stage(invocation.stderr, "write sync summary", &error);
                return 1;
            }
            0
        }
        Err(error) => {
            report::stage(invocation.stderr, "encode sync summary", &error);
            1
        }
    }
}

fn join<T>(first: Result<T, String>, second: Result<(), String>) -> Result<T, String> {
    match (first, second) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(first), Err(second)) => Err(format!("{first}\n{second}")),
    }
}
