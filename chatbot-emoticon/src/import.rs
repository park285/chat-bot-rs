use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use chatbot_platform::digest::{sha256, sha256_parts};
use chatbot_platform::errorchain::Chain;
use chatbot_platform::jsonstrict::JsonObject;
use chatbot_state::storage::statedb::StateDb;
use serde::Serialize;
use sqlitedb::rusqlite::{OptionalExtension, params};
use sqlitedb::{Role, WriteOptions};

use super::catalog::{Catalog, CategoryRecord, ItemRecord};
use super::manifest::Manifest;
use super::root::{PackRoot, clean_relative, content_type, read_bounded};
use super::transcode;
use super::{Error, MAX_IMAGE_BYTES, MAX_MANIFEST_BYTES};

const MANIFEST_FILE: &str = "manifest.json";
const MAX_PACK_NAME_BYTES: usize = 64;
const BLOB_SYNC_BATCH: usize = 16;

const READ_PACK_SQL: &str = include_str!("queries/read_pack.sql");
const UPSERT_PACK_SQL: &str = include_str!("queries/upsert_pack.sql");
const DELETE_PACK_ITEMS_SQL: &str = include_str!("queries/delete_pack_items.sql");
const DELETE_PACK_CATEGORIES_SQL: &str = include_str!("queries/delete_pack_categories.sql");
const INSERT_CATEGORY_SQL: &str = include_str!("queries/insert_category.sql");
const INSERT_BLOB_SQL: &str = include_str!("queries/insert_blob.sql");
const INSERT_ITEM_SQL: &str = include_str!("queries/insert_item.sql");
const PRUNE_ORPHAN_BLOBS_SQL: &str = include_str!("queries/prune_orphan_blobs.sql");
const DELETE_PACK_SQL: &str = include_str!("queries/delete_pack.sql");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedBlob {
    pub sha256: [u8; 32],
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCategory {
    pub name: String,
    pub aliases_json: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedItem {
    pub key: String,
    pub category_position: usize,
    pub file_path: String,
    pub content_type: &'static str,
    pub blob_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPack {
    pub name: String,
    pub command: String,
    pub content_sha256: [u8; 32],
    pub categories: Vec<PreparedCategory>,
    pub items: Vec<PreparedItem>,
    pub blobs: Vec<PreparedBlob>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Updated,
    Unchanged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub pack: String,
    pub status: SyncStatus,
    pub revision: i64,
    pub items: usize,
    pub blobs: usize,
    pub total_bytes: usize,
}

type BuiltCategories = (Vec<CategoryRecord>, HashMap<String, usize>);
type BuiltItems = (Vec<ItemRecord>, Vec<PreparedBlob>);
type ExistingPack = (String, i64, Vec<u8>);
type LoadedFile = (&'static str, [u8; 32]);

pub fn is_safe_pack_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PACK_NAME_BYTES
        && name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

impl PreparedPack {
    pub fn from_dir(raw_name: &str, pack_dir: &Path) -> Result<Self, Error> {
        let name = raw_name.trim();
        if !is_safe_pack_name(name) {
            return Err(Error::PackNotFound(raw_name.to_owned()));
        }
        let root = open_pack_root(name, pack_dir)?;
        let raw_manifest = read_manifest(name, &root)?;
        let manifest = Manifest::decode(&raw_manifest)?;
        let command = validate_manifest_header(&manifest)?;
        let built_categories = build_categories(&manifest);
        validate_manifest_structure(name, &command, &manifest, &built_categories)?;
        let built_items = build_items(&manifest, &built_categories.1, &root)?;
        Catalog::compile_records(name, &command, &built_categories.0, &built_items.0)?;
        Ok(finalize_pack(
            name,
            command,
            built_categories.0,
            built_items,
        ))
    }

    pub fn total_bytes(&self) -> usize {
        self.blobs.iter().map(|blob| blob.data.len()).sum()
    }
}

fn validate_manifest_header(manifest: &Manifest) -> Result<String, Error> {
    if manifest.version != 1 {
        return Err(Error::InvalidManifest("unsupported version".to_owned()));
    }
    let command = manifest.command.trim().to_owned();
    if command.is_empty() {
        return Err(Error::InvalidManifest("command is required".to_owned()));
    }
    if manifest.items.is_empty() {
        return Err(Error::InvalidManifest("items must not be empty".to_owned()));
    }
    Ok(command)
}

fn validate_manifest_structure(
    name: &str,
    command: &str,
    manifest: &Manifest,
    (categories, category_positions): &BuiltCategories,
) -> Result<(), Error> {
    let mut placeholders = Vec::with_capacity(manifest.items.len());
    for (index, JsonObject(spec)) in manifest.items.iter().enumerate() {
        let category_index = *category_positions
            .get(spec.category.trim())
            .ok_or_else(|| {
                Error::InvalidManifest(format!(
                    "item[{index}]: unknown category {:?}",
                    spec.category
                ))
            })?;
        let relative = clean_relative(spec.file.trim()).ok_or_else(|| {
            Error::InvalidManifest(format!("item[{index}]: invalid file path {:?}", spec.file))
        })?;
        placeholders.push(ItemRecord {
            key: spec.key.trim().to_owned(),
            category_index,
            file: relative,
            content_type: "image/jpeg",
            blob_sha256: [0; 32],
        });
    }
    Catalog::compile_records(name, command, categories, &placeholders).map(drop)
}

fn open_pack_root(name: &str, pack_dir: &Path) -> Result<PackRoot, Error> {
    PackRoot::open(pack_dir).map_err(|error| map_missing(name, "open emoticon pack dir", &error))
}

fn read_manifest(name: &str, root: &PackRoot) -> Result<Vec<u8>, Error> {
    let (file, metadata) = root
        .open_file(MANIFEST_FILE)
        .map_err(|error| map_missing(name, "open emoticon manifest", &error))?;
    if !metadata.is_file() {
        return Err(Error::InvalidManifest(
            "manifest must be a regular file".to_owned(),
        ));
    }
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(Error::InvalidManifest(format!(
            "manifest exceeds {MAX_MANIFEST_BYTES} bytes"
        )));
    }
    read_bounded(file, MAX_MANIFEST_BYTES)
        .map_err(|error| Error::io("read emoticon manifest", &error))
}

fn map_missing(name: &str, context: &str, error: &io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::PackNotFound(name.to_owned())
    } else {
        Error::io(context, error)
    }
}

fn build_categories(manifest: &Manifest) -> BuiltCategories {
    let mut records = Vec::with_capacity(manifest.categories.len());
    let mut by_name = HashMap::with_capacity(manifest.categories.len());
    for (position, JsonObject(spec)) in manifest.categories.iter().enumerate() {
        let name = spec.name.trim().to_owned();
        let aliases: Vec<String> = spec
            .aliases
            .iter()
            .map(|alias| alias.trim().to_owned())
            .collect();
        by_name.entry(name.clone()).or_insert(position);
        records.push(CategoryRecord { name, aliases });
    }
    (records, by_name)
}

fn build_items(
    manifest: &Manifest,
    category_positions: &HashMap<String, usize>,
    root: &PackRoot,
) -> Result<BuiltItems, Error> {
    let mut file_cache: HashMap<String, LoadedFile> = HashMap::new();
    let mut blobs_by_hash: BTreeMap<[u8; 32], PreparedBlob> = BTreeMap::new();
    let mut items = Vec::with_capacity(manifest.items.len());
    for (index, JsonObject(spec)) in manifest.items.iter().enumerate() {
        let category_index = *category_positions
            .get(spec.category.trim())
            .ok_or_else(|| {
                Error::InvalidManifest(format!(
                    "item[{index}]: unknown category {:?}",
                    spec.category
                ))
            })?;
        let relative = clean_relative(spec.file.trim()).ok_or_else(|| {
            Error::InvalidManifest(format!("item[{index}]: invalid file path {:?}", spec.file))
        })?;
        let (final_type, blob_sha256) = if let Some(&cached) = file_cache.get(&relative) {
            cached
        } else {
            let (final_type, blob) = load_optimized_blob(root, &relative, index)?;
            let hash = blob.sha256;
            blobs_by_hash.entry(hash).or_insert(blob);
            file_cache.insert(relative.clone(), (final_type, hash));
            (final_type, hash)
        };
        items.push(ItemRecord {
            key: spec.key.trim().to_owned(),
            category_index,
            file: relative,
            content_type: final_type,
            blob_sha256,
        });
    }
    Ok((items, blobs_by_hash.into_values().collect()))
}

fn load_optimized_blob(
    root: &PackRoot,
    relative: &str,
    index: usize,
) -> Result<(&'static str, PreparedBlob), Error> {
    let (file, metadata) = root.open_file(relative).map_err(|error| {
        Error::InvalidManifest(format!(
            "item[{index}]: open file {relative:?}: {error}",
            error = Chain(&error)
        ))
    })?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_IMAGE_BYTES {
        return Err(Error::InvalidManifest(format!(
            "item[{index}]: invalid file {relative:?}"
        )));
    }
    let raw = read_bounded(file, MAX_IMAGE_BYTES).map_err(|error| {
        Error::InvalidManifest(format!(
            "item[{index}]: read file {relative:?}: {error}",
            error = Chain(&error)
        ))
    })?;
    if raw.is_empty() {
        return Err(Error::InvalidManifest(format!(
            "item[{index}]: empty file {relative:?}"
        )));
    }
    let detected = content_type(relative, &raw);
    let (final_type, final_data) = transcode::smaller(detected, raw);
    let digest = sha256(&final_data);
    Ok((
        final_type,
        PreparedBlob {
            sha256: digest,
            data: final_data,
        },
    ))
}

fn finalize_pack(
    name: &str,
    command: String,
    category_records: Vec<CategoryRecord>,
    (item_records, blobs): BuiltItems,
) -> PreparedPack {
    let categories: Vec<PreparedCategory> = category_records
        .into_iter()
        .map(|category| PreparedCategory {
            name: category.name,
            aliases_json: serde_json::to_string(&category.aliases)
                .unwrap_or_else(|_| "[]".to_owned()),
        })
        .collect();
    let items: Vec<PreparedItem> = item_records
        .into_iter()
        .map(|item| PreparedItem {
            key: item.key,
            category_position: item.category_index,
            file_path: item.file,
            content_type: item.content_type,
            blob_sha256: item.blob_sha256,
        })
        .collect();
    let mut pack = PreparedPack {
        name: name.to_owned(),
        command,
        content_sha256: [0; 32],
        categories,
        items,
        blobs,
    };
    pack.content_sha256 = compute_content_digest(&pack);
    pack
}

fn compute_content_digest(pack: &PreparedPack) -> [u8; 32] {
    let mut parts: Vec<Vec<u8>> =
        Vec::with_capacity(2 + pack.categories.len() * 2 + pack.items.len() * 5);
    parts.push(pack.name.as_bytes().to_vec());
    parts.push(pack.command.as_bytes().to_vec());
    for category in &pack.categories {
        parts.push(category.name.as_bytes().to_vec());
        parts.push(category.aliases_json.as_bytes().to_vec());
    }
    for item in &pack.items {
        parts.push(item.key.as_bytes().to_vec());
        let category_pos = u64::try_from(item.category_position).unwrap_or(u64::MAX);
        parts.push(category_pos.to_le_bytes().to_vec());
        parts.push(item.file_path.as_bytes().to_vec());
        parts.push(item.content_type.as_bytes().to_vec());
        parts.push(item.blob_sha256.to_vec());
    }
    let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    sha256_parts(&slices)
}

pub async fn sync_pack<R: Role>(db: &StateDb<R>, pack: PreparedPack) -> Result<SyncReport, Error> {
    let total_bytes = pack.total_bytes();
    let item_count = pack.items.len();
    let blob_count = pack.blobs.len();
    let pack_name = pack.name.clone();
    if let Some(revision) = unchanged_revision(db, &pack.name, pack.content_sha256).await? {
        return Ok(SyncReport {
            pack: pack_name,
            status: SyncStatus::Unchanged,
            revision,
            items: item_count,
            blobs: blob_count,
            total_bytes,
        });
    }
    stage_blobs(db, pack.blobs).await?;
    let meta = PreparedMetadata {
        name: pack.name,
        command: pack.command,
        content_sha256: pack.content_sha256,
        categories: pack.categories,
        items: pack.items,
    };
    let (status, revision) = db
        .write(WriteOptions::default(), move |tx| {
            apply_sync_metadata(tx, &meta)
        })
        .await
        .map_err(|error| {
            Error::Storage(format!(
                "sync emoticon pack: {error}",
                error = Chain(&error)
            ))
        })?;
    Ok(SyncReport {
        pack: pack_name,
        status,
        revision,
        items: item_count,
        blobs: blob_count,
        total_bytes,
    })
}

struct PreparedMetadata {
    name: String,
    command: String,
    content_sha256: [u8; 32],
    categories: Vec<PreparedCategory>,
    items: Vec<PreparedItem>,
}

async fn unchanged_revision<R: Role>(
    db: &StateDb<R>,
    name: &str,
    expected_sha256: [u8; 32],
) -> Result<Option<i64>, Error> {
    let pack_name = name.to_owned();
    db.read(move |connection| {
        let existing: Option<ExistingPack> = connection
            .prepare_cached(READ_PACK_SQL)
            .map_err(|error| storage_sql("prepare emoticon pack check", &error))?
            .query_row([pack_name], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
            .map_err(|error| storage_sql("read emoticon pack check", &error))?;
        Ok(existing
            .filter(|(_, _, digest)| digest.as_slice() == expected_sha256.as_slice())
            .map(|(_, revision, _)| revision))
    })
    .await
}

async fn stage_blobs<R: Role>(db: &StateDb<R>, blobs: Vec<PreparedBlob>) -> Result<(), Error> {
    let mut pending = blobs.into_iter();
    loop {
        let batch: Vec<PreparedBlob> = pending.by_ref().take(BLOB_SYNC_BATCH).collect();
        if batch.is_empty() {
            return Ok(());
        }
        db.write(WriteOptions::default(), move |tx| {
            insert_pack_blobs(tx, &batch)
        })
        .await
        .map_err(|error| {
            Error::Storage(format!(
                "stage emoticon blobs: {error}",
                error = Chain(&error)
            ))
        })?;
    }
}

fn apply_sync_metadata(
    tx: &chatbot_state::storage::statedb::Tx<'_>,
    pack: &PreparedMetadata,
) -> Result<(SyncStatus, i64), sqlitedb::rusqlite::Error> {
    let existing: Option<ExistingPack> = tx
        .query_row(READ_PACK_SQL, [&pack.name], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    if let Some((_, revision, digest)) = existing
        && digest.as_slice() == pack.content_sha256.as_slice()
    {
        return Ok((SyncStatus::Unchanged, revision));
    }
    let revision: i64 = tx.query_row(
        UPSERT_PACK_SQL,
        params![
            pack.name,
            pack.command,
            pack.content_sha256.as_slice(),
            tx.now_ms()
        ],
        |row| row.get(0),
    )?;
    tx.execute(DELETE_PACK_ITEMS_SQL, [&pack.name])?;
    tx.execute(DELETE_PACK_CATEGORIES_SQL, [&pack.name])?;
    insert_pack_rows(tx, pack)?;
    tx.execute(PRUNE_ORPHAN_BLOBS_SQL, [])?;
    Ok((SyncStatus::Updated, revision))
}

fn insert_pack_blobs(
    tx: &chatbot_state::storage::statedb::Tx<'_>,
    blobs: &[PreparedBlob],
) -> Result<(), sqlitedb::rusqlite::Error> {
    let mut statement = tx.prepare_cached(INSERT_BLOB_SQL)?;
    for blob in blobs {
        let byte_len = i64::try_from(blob.data.len()).unwrap_or(i64::MAX);
        statement.execute(params![
            blob.sha256.as_slice(),
            byte_len,
            blob.data.as_slice()
        ])?;
    }
    Ok(())
}

fn insert_pack_rows(
    tx: &chatbot_state::storage::statedb::Tx<'_>,
    pack: &PreparedMetadata,
) -> Result<(), sqlitedb::rusqlite::Error> {
    let mut insert_category = tx.prepare_cached(INSERT_CATEGORY_SQL)?;
    for (position, category) in pack.categories.iter().enumerate() {
        let position = i64::try_from(position).unwrap_or(i64::MAX);
        insert_category.execute(params![
            pack.name,
            position,
            category.name,
            category.aliases_json
        ])?;
    }
    let mut insert_item = tx.prepare_cached(INSERT_ITEM_SQL)?;
    for (position, item) in pack.items.iter().enumerate() {
        let position = i64::try_from(position).unwrap_or(i64::MAX);
        let category_pos = i64::try_from(item.category_position).unwrap_or(i64::MAX);
        insert_item.execute(params![
            pack.name,
            position,
            item.key,
            category_pos,
            item.file_path,
            item.content_type,
            item.blob_sha256.as_slice()
        ])?;
    }
    Ok(())
}

pub fn discover_packs(base_dir: &Path, only_pack: Option<&str>) -> Result<Vec<String>, Error> {
    if let Some(pack_name) = only_pack {
        let trimmed = pack_name.trim();
        if !is_safe_pack_name(trimmed) {
            return Err(Error::PackNotFound(pack_name.to_owned()));
        }
        return Ok(vec![trimmed.to_owned()]);
    }
    let mut names = Vec::new();
    let entries =
        fs::read_dir(base_dir).map_err(|error| Error::io("read emoticon source dir", &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::io("read emoticon source entry", &error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| Error::io("stat emoticon source entry", &error))?;
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_safe_pack_name(&name) {
            names.push(name);
        }
    }
    names.sort();
    if names.is_empty() {
        return Err(Error::PackNotFound(base_dir.display().to_string()));
    }
    Ok(names)
}

pub async fn sync_dir<R: Role>(
    db: &StateDb<R>,
    base_dir: &Path,
    only_pack: Option<&str>,
) -> Result<Vec<SyncReport>, Error> {
    let base = base_dir.to_path_buf();
    let filter = only_pack.map(str::to_owned);
    let names = tokio::task::spawn_blocking(move || discover_packs(&base, filter.as_deref()))
        .await
        .map_err(|error| Error::Storage(format!("discover emoticon packs: {error}")))??;
    let mut reports = Vec::with_capacity(names.len());
    for name in names {
        let pack_dir = base_dir.join(&name);
        let pack_name = name.clone();
        let prepared =
            tokio::task::spawn_blocking(move || PreparedPack::from_dir(&pack_name, &pack_dir))
                .await
                .map_err(|error| Error::Storage(format!("prepare emoticon pack: {error}")))??;
        reports.push(sync_pack(db, prepared).await?);
    }
    Ok(reports)
}

pub async fn delete_pack<R: Role>(db: &StateDb<R>, raw_name: &str) -> Result<bool, Error> {
    let name = raw_name.trim();
    if !is_safe_pack_name(name) {
        return Ok(false);
    }
    let name = name.to_owned();
    db.write(WriteOptions::default(), move |tx| {
        let deleted = tx.execute(DELETE_PACK_SQL, [&name])?;
        if deleted > 0 {
            tx.execute(PRUNE_ORPHAN_BLOBS_SQL, [])?;
        }
        Ok::<_, sqlitedb::rusqlite::Error>(deleted > 0)
    })
    .await
    .map_err(|error| {
        Error::Storage(format!(
            "delete emoticon pack: {error}",
            error = Chain(&error)
        ))
    })
}

fn storage_sql(context: &str, error: &sqlitedb::rusqlite::Error) -> Error {
    Error::Storage(format!("{context}: {error}", error = Chain(error)))
}
