use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::support::{Pack, decode_hex};
use crate::bot::emoticon::{
    DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW, Emoticons, Error, PreparedPack, RateLimiter, Request,
    Response, Settings, Store, sync_pack,
};
use crate::bot::parse::Command;
use crate::platform::digest::sha256_hex;
use crate::tests::support::TempState;

const GOLDEN: &str = include_str!("../testdata/respond.jsonl");
const FOLD: &str = "\u{200b}";
const FOLD_WIDTH: usize = 500;
const LOAD_FAILED: &str = "이모티콘을 불러오지 못했습니다. 잠시 후 다시 시도해주세요.";

#[derive(Deserialize)]
struct Step {
    text: String,
    user: String,
    room: String,
    at_ms: u64,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    #[serde(default)]
    limit: usize,
    manifest: Option<String>,
    manifest_hex: Option<String>,
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    links: BTreeMap<String, String>,
    steps: Vec<Step>,
    outputs: Vec<Vec<Value>>,
    #[serde(default)]
    previous: Option<Value>,
    #[serde(default)]
    reason: Option<String>,
}

impl Case {
    fn pack(&self) -> Pack<'_> {
        let manifest = self
            .manifest
            .as_ref()
            .map(|text| text.clone().into_bytes())
            .or_else(|| self.manifest_hex.as_deref().map(decode_hex));
        Pack {
            manifest,
            files: self
                .files
                .iter()
                .map(|(path, data)| (path.clone(), decode_hex(data)))
                .collect(),
            links: self
                .links
                .iter()
                .map(|(path, target)| (path.as_str(), target.as_str()))
                .collect(),
        }
    }

    async fn replay(&self, state: &TempState) -> Vec<Vec<Value>> {
        let directory = tempfile::tempdir().expect("temporary directory");
        self.pack().write(directory.path());
        match PreparedPack::from_dir("packcon", &directory.path().join("packcon")) {
            Ok(prepared) => {
                sync_pack(&state.db, prepared).await.expect("sync pack");
                self.run_steps(state).await
            }
            Err(Error::PackNotFound(_)) => self.run_steps(state).await,
            Err(Error::InvalidManifest(_) | Error::Io(_)) => self
                .steps
                .iter()
                .map(|step| {
                    if matches!(Command::parse(&step.text), Some(Command::Emoticon(_))) {
                        vec![json!({"text": LOAD_FAILED})]
                    } else {
                        vec![json!({"ignored": true})]
                    }
                })
                .collect(),
            Err(other) => panic!("{}: unexpected prepare error: {other}", self.name),
        }
    }

    async fn run_steps(&self, state: &TempState) -> Vec<Vec<Value>> {
        let limit = std::num::NonZeroUsize::new(self.limit).unwrap_or(DEFAULT_RATE_LIMIT);
        let store =
            Store::new(Arc::clone(&state.db), Settings::default(), None).with_picker(|len| len / 2);
        let emoticons = Emoticons::new(store, RateLimiter::new(limit, DEFAULT_RATE_WINDOW));
        let start = Instant::now();
        let mut results = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let Some(Command::Emoticon(command)) = Command::parse(&step.text) else {
                results.push(vec![json!({"ignored": true})]);
                continue;
            };
            let request = Request {
                pack: command.pack,
                query: command.query().to_owned(),
                sub_arg: command.sub_arg(),
                room: step.room.clone(),
                user: step.user.clone(),
                at: start + Duration::from_millis(step.at_ms),
            };
            results.push(vec![event(emoticons.respond(&request).await)]);
        }
        results
    }
}

fn event(response: Response) -> Value {
    match response {
        Response::Text(reply) => {
            json!({"text": reply.text.replace(&FOLD.repeat(FOLD_WIDTH), "<fold>")})
        }
        Response::Image(image) => {
            json!({"image": sha256_hex(&image.data), "content_type": image.content_type})
        }
    }
}

#[tokio::test]
async fn recorded_command_scenarios_produce_the_same_replies() {
    let state = TempState::open().await;
    let mut failures = Vec::new();
    let mut checked = 0;
    for line in GOLDEN.lines() {
        let case: Case = serde_json::from_str(line).expect("golden line");
        assert_eq!(
            case.previous.is_some(),
            case.reason.is_some(),
            "{}",
            case.name
        );
        let _ = crate::bot::emoticon::delete_pack(&state.db, "packcon")
            .await
            .expect("reset pack");
        let actual = case.replay(&state).await;
        if let Some((index, (got, want))) = actual
            .iter()
            .zip(&case.outputs)
            .enumerate()
            .find(|(_, (got, want))| got != want)
        {
            failures.push(format!(
                "{} step {index}: got {} want {}",
                case.name,
                Value::from(got.clone()),
                Value::from(want.clone())
            ));
        } else if actual.len() != case.outputs.len() {
            failures.push(format!("{}: step count differs", case.name));
        }
        checked += 1;
    }
    state.close().await;
    assert!(checked >= 100, "{checked}");
    assert_eq!(failures, Vec::<String>::new());
}
