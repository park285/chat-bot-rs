use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use crate::bot::emoticon::{PreparedPack, Settings, Store, SyncReport, sync_pack};
use crate::storage::statedb::StateDb;
use crate::tests::support::TempState;

pub const JPEG: [u8; 14] = [
    0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0xff, 0xd9,
];

pub fn jpeg(seed: u8) -> Vec<u8> {
    let mut data = JPEG.to_vec();
    data.push(seed);
    data
}

pub fn decode_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex byte"))
        .collect()
}

pub struct Pack<'a> {
    pub manifest: Option<Vec<u8>>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub links: BTreeMap<&'a str, &'a str>,
}

impl Pack<'_> {
    pub fn write(&self, base: &Path) {
        let pack = base.join("packcon");
        fs::create_dir_all(&pack).expect("pack dir");
        for (relative, data) in &self.files {
            let path = pack.join(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("file dir");
            fs::write(&path, data).expect("write file");
        }
        for (relative, target) in &self.links {
            let path = pack.join(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("link dir");
            std::os::unix::fs::symlink(target, &path).expect("symlink");
        }
        if let Some(manifest) = &self.manifest {
            fs::write(pack.join("manifest.json"), manifest).expect("write manifest");
        }
    }
}

pub fn sample_manifest() -> String {
    serde_json::json!({
        "version": 1,
        "pack": "packcon",
        "command": "팩콘",
        "categories": [
            {"name": "욕설", "aliases": ["욕"], "description": "욕설 계열"},
            {"name": "협박", "description": "협박 계열"}
        ],
        "items": [
            {"key": "썰스", "category": "욕설", "file": "images/001.jpg"},
            {"key": "썰스", "category": "욕설", "file": "images/002.jpg"},
            {"key": "vb", "category": "욕설", "file": "images/003.jpg"},
            {"key": "죽어", "category": "협박", "file": "images/004.jpg"}
        ]
    })
    .to_string()
}

pub fn sample_pack() -> Pack<'static> {
    Pack {
        manifest: Some(sample_manifest().into_bytes()),
        files: (1..=4)
            .map(|seed| (format!("images/00{seed}.jpg"), jpeg(seed)))
            .collect(),
        links: BTreeMap::new(),
    }
}

pub async fn sync_fixture_pack(db: &StateDb, pack: &Pack<'_>) -> SyncReport {
    let directory = tempfile::tempdir().expect("tempdir");
    pack.write(directory.path());
    let prepared =
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")).expect("prepare pack");
    sync_pack(db, prepared).await.expect("sync pack")
}

pub async fn sample_store(settings: Settings) -> (TempState, Store) {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let store = Store::new(Arc::clone(&state.db), settings, None).with_picker(|_| 0);
    (state, store)
}

pub async fn sync_manifest(db: &StateDb, manifest: &str) -> SyncReport {
    let mut pack = sample_pack();
    pack.manifest = Some(manifest.as_bytes().to_vec());
    sync_fixture_pack(db, &pack).await
}

#[derive(Default)]
pub struct Recorded {
    pub lookups: BTreeMap<String, usize>,
    pub evictions: BTreeMap<&'static str, usize>,
    pub outcomes: BTreeMap<String, usize>,
    pub state: (usize, usize),
}

#[derive(Default)]
pub struct Recorder(pub std::sync::Mutex<Recorded>);

impl Recorder {
    pub fn take(&self) -> Recorded {
        std::mem::take(&mut *self.0.lock().expect("recorder lock"))
    }
}

impl crate::bot::emoticon::Observer for Recorder {
    fn observe_emoticon_lookup(
        &self,
        path: crate::bot::emoticon::CachePath,
        result: crate::bot::emoticon::Lookup,
    ) {
        let key = format!("{}:{}", path.as_str(), result.as_str());
        *self
            .0
            .lock()
            .expect("recorder lock")
            .lookups
            .entry(key)
            .or_default() += 1;
    }

    fn observe_emoticon_eviction(&self, reason: crate::bot::emoticon::Eviction) {
        *self
            .0
            .lock()
            .expect("recorder lock")
            .evictions
            .entry(reason.as_str())
            .or_default() += 1;
    }

    fn observe_emoticon_cache_state(&self, entries: usize, bytes: usize) {
        self.0.lock().expect("recorder lock").state = (entries, bytes);
    }

    fn observe_emoticon_load(
        &self,
        path: crate::bot::emoticon::CachePath,
        outcome: crate::bot::emoticon::LoadOutcome,
        _elapsed: std::time::Duration,
    ) {
        let key = format!("{}:{}", path.as_str(), outcome.as_str());
        *self
            .0
            .lock()
            .expect("recorder lock")
            .outcomes
            .entry(key)
            .or_default() += 1;
    }
}
