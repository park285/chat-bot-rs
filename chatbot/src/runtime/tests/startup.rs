use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

use std::os::unix::fs::PermissionsExt;

use super::super::Production;
use super::support::{Fixture, run};
use crate::app::tests::cert;
use crate::tests::support::valkey;

const GOLDEN: &str = include_str!("../testdata/startup.jsonl");

#[derive(Deserialize)]
struct Row {
    name: String,
    args: Vec<String>,
    #[serde(default)]
    unset: Vec<String>,
    #[serde(default)]
    set: BTreeMap<String, String>,
    #[serde(default)]
    fresh: Option<String>,
    code: u8,
    stderr: Vec<Value>,
    #[serde(default)]
    stdout: Option<Value>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    valkey: bool,
}

fn normalized(text: &str, directory: &str) -> Vec<Value> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let line = line.replace(directory, "<DIR>");
            match serde_json::from_str::<Value>(&line) {
                Ok(Value::Object(mut fields)) => {
                    fields.remove("time");
                    fields.remove("source");
                    Value::Object(fields)
                }
                _ => Value::String(line),
            }
        })
        .collect()
}

fn prepare(row: &Row, valkey: Option<&str>) -> Fixture {
    let mut fixture = Fixture::new();
    let identity = cert::localhost(fixture.directory.path());
    let directory = fixture
        .directory
        .path()
        .to_str()
        .expect("utf-8 path")
        .to_owned();
    std::fs::create_dir(fixture.directory.path().join("empty")).expect("create empty directory");
    for name in &row.unset {
        fixture.vars.remove(name);
    }
    for (name, value) in &row.set {
        let value = value
            .replace("@DIR@", &directory)
            .replace("@CA@", identity.ca_file.to_str().expect("utf-8 path"))
            .replace("@CERT@", identity.cert_file.to_str().expect("utf-8 path"))
            .replace("@KEY@", identity.key_file.to_str().expect("utf-8 path"));
        fixture.set(name, &value);
    }
    if let Some(address) = valkey {
        fixture.set("VALKEY_URL", &format!("redis://{address}/0"));
    }
    fixture
}

async fn replay(row: &Row, valkey: Option<&str>) -> Option<String> {
    let fixture = prepare(row, valkey);
    let args: Vec<&str> = std::iter::once("chat-bot")
        .chain(row.args.iter().map(String::as_str))
        .collect();
    if row.fresh.as_deref() == Some("existing") {
        let seeded = run(
            fixture.env(),
            &["chat-bot", "--fresh-install"],
            Production,
            CancellationToken::new(),
        )
        .await;
        assert_eq!(seeded.code, 0, "{}: {}", row.name, seeded.stderr);
    }
    if let Some(mode) = &row.mode {
        let bits = u32::from_str_radix(mode, 8).expect("octal mode");
        std::fs::set_permissions(
            fixture.directory.path().join("state"),
            std::fs::Permissions::from_mode(bits),
        )
        .expect("set state directory mode");
    }
    let outcome = run(fixture.env(), &args, Production, CancellationToken::new()).await;
    let directory = fixture
        .directory
        .path()
        .to_str()
        .expect("utf-8 path")
        .to_owned();
    let stderr = normalized(&outcome.stderr, &directory);
    let stdout = row
        .stdout
        .as_ref()
        .map(|_| serde_json::from_str::<Value>(&outcome.stdout).expect("stdout json"));
    let observed = (outcome.code, &stderr, stdout.as_ref());
    (observed != (row.code, &row.stderr, row.stdout.as_ref()))
        .then(|| format!("{}: {observed:?}", row.name))
}

#[tokio::test]
async fn startup_outcomes_match_the_golden_corpus() {
    let valkey = match valkey::connect().await {
        Some(_) => std::env::var("TEST_VALKEY_ADDR").ok(),
        None => None,
    };
    let mut mismatches = Vec::new();
    for line in GOLDEN.lines() {
        let row: Row = serde_json::from_str(line).expect("golden row");
        if row.valkey && valkey.is_none() {
            continue;
        }
        mismatches.extend(replay(&row, valkey.as_deref().filter(|_| row.valkey)).await);
    }
    assert_eq!(mismatches, Vec::<String>::new());
}
