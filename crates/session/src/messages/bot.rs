use chatbot_platform::digest::sha256;
use serde::ser::{Serialize, SerializeMap, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use templates_sqlite::{OfflineStore, Operation, Snapshot, SqliteStore};

use templates::{Bundle, Contract, Entry, Key, Scope, Spec};
use thiserror::Error;

use super::specs::{OPTIONAL, REQUIRED};
use super::{Catalog, MissingKey, Node, Param, Table};

const CONTRACT: &str = "chatbot/ko/v1";
const TEMPLATE_FAILED: &str = "bot.errors.template_failed";
const PENDING_SUMMARY: &str = "bot.chat_summary.delivery_pending";

#[derive(Debug, Error)]
pub enum ContractError {
    #[error(transparent)]
    Store(#[from] templates_sqlite::Error),
    #[error(transparent)]
    Load(#[from] super::LoadError),
    #[error(transparent)]
    Parse(#[from] super::ParseError),
    #[error(transparent)]
    Missing(#[from] MissingKey),
    #[error("absolute state DB path outside the templates.db file family is required")]
    DatabasePath,
    #[error("inspect template database path")]
    Inspect(#[from] std::io::Error),
    #[error("template database has an existing SQLite companion file")]
    Occupied,
    #[error("invalid message template path {0:?}")]
    Path(String),
    #[error(transparent)]
    Template(#[from] templates::Error),
}

fn key(name: &str) -> Key {
    Key::new(name, "ko", "plain")
}

fn spec(name: &str, required: &[&str]) -> Spec {
    let mut spec = Spec::simple(key(name), required);
    if name == "bot.status.dashboard" {
        spec.optional.insert("Help".into());
    }
    spec
}

fn flatten(table: &Table, prefix: &str, entries: &mut Vec<Entry>) -> Result<(), ContractError> {
    for (part, node) in table {
        let name = format!("{prefix}{part}");
        if part.trim().is_empty() || part.contains('.') {
            return Err(ContractError::Path(name));
        }
        match node {
            Node::Table(children) => flatten(children, &format!("{name}."), entries)?,
            Node::Text(text) if name == PENDING_SUMMARY && text.trim().is_empty() => {}
            Node::Text(text) => entries.push(Entry {
                key: key(&name),
                scope: Scope::Base,
                body: text.clone(),
            }),
        }
    }
    Ok(())
}

pub fn contract() -> Result<Contract, templates::Error> {
    Contract::new(
        CONTRACT,
        REQUIRED
            .iter()
            .chain(OPTIONAL)
            .map(|&(name, vars)| spec(name, vars)),
    )
}

fn optional(name: &str) -> bool {
    OPTIONAL.iter().any(|(key, _)| *key == name)
}

fn from_yaml(catalog: &Catalog) -> Result<Bundle, ContractError> {
    for &(name, _) in REQUIRED {
        if catalog.lookup(name).is_none() {
            return Err(MissingKey(name.to_owned()).into());
        }
    }
    let mut entries = Vec::new();
    flatten(&catalog.root, "", &mut entries)?;
    let defaults = Catalog::from_yaml(include_str!("../../../../configs/messages.ko.yml"))?;
    for entry in &mut entries {
        if optional(&entry.key.name) {
            entry.scope = Scope::Global;
        }
    }
    for &(name, _) in OPTIONAL {
        if matches!(catalog.resolve(name), Some(Node::Table(_))) {
            return Err(ContractError::Path(name.into()));
        }
        let body = defaults
            .lookup(name)
            .ok_or_else(|| MissingKey(name.to_owned()))?;
        entries.push(Entry {
            key: key(name),
            scope: Scope::Base,
            body: body.to_owned(),
        });
    }
    Ok(Bundle {
        id: "initial".into(),
        contract_id: CONTRACT.into(),
        defaults_ref: "messages.ko.yml".into(),
        entries,
    })
}

pub fn database_path(state: &Path) -> Result<PathBuf, ContractError> {
    if !state.is_absolute()
        || state.file_name().is_none_or(|name| {
            matches!(
                name.as_encoded_bytes(),
                b"templates.db"
                    | b"templates.db-wal"
                    | b"templates.db-shm"
                    | b"templates.db-journal"
                    | b"templates.db.lock"
            )
        })
    {
        return Err(ContractError::DatabasePath);
    }
    let database = state.with_file_name("templates.db");
    check_files(state)?;
    check_files(&database)?;
    Ok(database)
}

fn check_files(path: &Path) -> Result<(), ContractError> {
    use std::os::unix::fs::MetadataExt;
    for suffix in ["", "-wal", "-shm", "-journal", ".lock"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::symlink_metadata(file) {
            Ok(info) if info.is_file() && info.nlink() == 1 => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(ContractError::DatabasePath),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub async fn install(path: &Path, source: &Path) -> Result<(), ContractError> {
    for suffix in ["-wal", "-shm", "-journal", ".lock"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::symlink_metadata(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(ContractError::Occupied),
            Err(error) => return Err(error.into()),
        }
    }
    let catalog = Catalog::from_path(
        source
            .to_str()
            .ok_or_else(|| ContractError::Path(source.display().to_string()))?,
    )?;
    let bundle = from_yaml(&catalog)?;
    let store = SqliteStore::create(
        path,
        contract()?,
        bundle,
        Operation {
            id: "initial".into(),
            expected_generation: 0,
            actor: "chat-bot".into(),
            reason: "initial Korean messages".into(),
        },
    )
    .await?;
    store.close().await?;
    Ok(())
}

fn active(path: &Path) -> Result<(i64, Bundle), templates_sqlite::Error> {
    let store = OfflineStore::open(path)?;
    let active = store.load(None)?;
    if active.0 > 1 {
        let (_, initial) = store.load(Some(1))?;
        summary_notices(&initial).map_err(|_| templates_sqlite::Error::InvalidSnapshot)?;
    }
    Ok(active)
}

pub async fn check(path: PathBuf) -> Result<i64, ContractError> {
    tokio::task::spawn_blocking(move || {
        let (generation, bundle) = active(&path)?;
        check_scopes(&bundle)?;
        contract()?.validate(bundle)?;
        Ok(generation)
    })
    .await
    .map_err(templates_sqlite::Error::from)?
}

pub fn check_scopes(bundle: &Bundle) -> Result<(), ContractError> {
    for entry in &bundle.entries {
        if matches!(&entry.scope, Scope::Channel(_))
            || matches!(&entry.scope, Scope::Room(id) if id.is_empty() || id.trim() != id)
        {
            return Err(ContractError::Path(entry.key.name.clone()));
        }
    }
    Ok(())
}

struct Arguments<'a>(&'a [Param<'a>]);

impl Serialize for Arguments<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut args = serializer.serialize_map(Some(self.0.len()))?;
        for (index, &(name, value)) in self.0.iter().enumerate() {
            if !self.0[..index].iter().any(|&(seen, _)| seen == name) {
                args.serialize_entry(name, &format_args!("{value}"))?;
            }
        }
        args.end()
    }
}

#[derive(Debug)]
pub(super) struct Published {
    pub(super) snapshot: Arc<Snapshot>,
    initial_notices: Option<[[u8; 32]; 3]>,
    global: BTreeMap<String, usize>,
    rooms: BTreeMap<String, BTreeMap<String, usize>>,
}

impl Published {
    fn index(snapshot: Arc<Snapshot>, initial: Option<&Bundle>) -> Result<Self, ContractError> {
        let mut global = BTreeMap::new();
        let mut rooms = BTreeMap::<String, BTreeMap<String, usize>>::new();
        for (index, entry) in snapshot.bundle().entries.iter().enumerate() {
            let name = &entry.key.name;
            match &entry.scope {
                Scope::Base
                    if matches!(
                        name.as_str(),
                        PENDING_SUMMARY | "bot.status.dashboard_with_help"
                    ) => {}
                Scope::Base => {
                    global.entry(name.clone()).or_insert(index);
                }
                Scope::Global => {
                    global.insert(name.clone(), index);
                }
                Scope::Room(room) if room.trim() == room => {
                    rooms
                        .entry(room.clone())
                        .or_default()
                        .insert(name.clone(), index);
                }
                Scope::Channel(_) | Scope::Room(_) => {
                    return Err(ContractError::Path(name.clone()));
                }
            }
        }
        Ok(Self {
            snapshot,
            initial_notices: initial.map(summary_notices).transpose()?,
            global,
            rooms,
        })
    }

    pub(super) fn text(&self, room: &str, name: &str) -> Option<&str> {
        let index = self
            .rooms
            .get(room)
            .and_then(|entries| entries.get(name))
            .or_else(|| self.global.get(name))?;
        Some(&self.snapshot.bundle().entries[*index].body)
    }

    pub(super) fn child_keys(&self, name: &str) -> Option<Vec<&str>> {
        let names: BTreeSet<_> = self
            .global
            .keys()
            .filter_map(|full| {
                full.strip_prefix(name)?
                    .strip_prefix('.')?
                    .split('.')
                    .next()
            })
            .collect();
        (!names.is_empty()).then(|| names.into_iter().collect())
    }
}

pub(super) fn summary_notices(bundle: &Bundle) -> Result<[[u8; 32]; 3], ContractError> {
    let lookup = |name: &str, scope: Scope| {
        bundle
            .entries
            .iter()
            .find(|entry| entry.key.name == name && entry.scope == scope)
            .map(|entry| sha256(entry.body.trim().as_bytes()))
    };
    let base = |name: &str| lookup(name, Scope::Base).ok_or_else(|| MissingKey(name.into()));
    let pending = lookup(PENDING_SUMMARY, Scope::Global)
        .map_or_else(|| base("bot.errors.generation_failed"), Ok)?;
    Ok([
        base("bot.chat_summary.progress")?,
        base("bot.chat_summary.empty")?,
        pending,
    ])
}

impl Catalog {
    pub async fn open(path: &Path) -> Result<Self, ContractError> {
        check_files(path)?;
        let store = SqliteStore::open(path, contract()?).await?;
        let snapshot = store.snapshot();
        let initial = if snapshot.generation > 1 {
            Some(store.bundle_at(1).await)
        } else {
            None
        };
        store.close().await?;
        Ok(Self {
            root: Table::new(),
            published: Some(Arc::new(Published::index(
                snapshot,
                initial.transpose()?.as_ref(),
            )?)),
        })
    }

    pub fn initial_summary_notices(&self) -> Option<[[u8; 32]; 3]> {
        self.published.as_ref()?.initial_notices
    }

    pub fn get_if_present(&self, room: &str, key: &str, params: &[Param<'_>]) -> Option<String> {
        let Some(published) = &self.published else {
            return self.lookup(key).map(|text| super::fill(text, params));
        };
        let source = published.text(room, key)?;
        if !source.contains('{') {
            return Some(source.to_owned());
        }
        let view = published.snapshot.for_room(room, "ko", "plain");
        Some(view.render_key(key, &Arguments(params)).unwrap_or_else(|error| {
            tracing::error!(message_key = key, error = %error, "message_template_render_failed");
            published.text(room, TEMPLATE_FAILED).expect("validated static template error message").to_owned()
        }))
    }
}
