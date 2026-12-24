mod delivery;
pub use delivery::{DeliverySettlement, StoredDelivery};

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use cache::flight::{FlightOptions, SingleFlight};
use cache::sieve::{Limits, SieveCache};
use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::statedb::StateDb;
use sqlitedb::rusqlite::OptionalExtension;

use super::cache::{Admit, Image, ImageCache, Key};
use super::catalog::{Candidates, Catalog, CategoryRecord, ItemRecord, Scope, normalize_token};
use super::import::is_safe_pack_name;
use super::reply::format_catalog;
use super::{
    CachePath, DEFAULT_MAX_CACHE_BYTES, DEFAULT_MAX_CACHE_ENTRIES, Error, LoadOutcome, Observer,
};

const MAX_REMEMBERED_PICKS: usize = 512;

const READ_PACK_REVISION_SQL: &str = include_str!("queries/read_pack_revision.sql");
const READ_PACK_SQL: &str = include_str!("queries/read_pack.sql");
const READ_CATEGORIES_SQL: &str = include_str!("queries/read_categories.sql");
const READ_ITEMS_SQL: &str = include_str!("queries/read_items.sql");
const READ_BLOB_SQL: &str = include_str!("queries/read_blob.sql");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub max_cache_bytes: usize,
    pub max_cache_entries: usize,
    pub stat_interval: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
            max_cache_entries: DEFAULT_MAX_CACHE_ENTRIES,
            stat_interval: Duration::ZERO,
        }
    }
}

struct Pack {
    name: String,
    generation: u64,
    revision: i64,
    checked_at_ms: AtomicU64,
    catalog: Catalog,
    rendered_catalog: OnceLock<Arc<str>>,
}

impl Pack {
    fn rendered_catalog(&self, rate_limit: usize) -> Arc<str> {
        let rendered = self
            .rendered_catalog
            .get_or_init(|| Arc::from(format_catalog(self.catalog.summary(), rate_limit)));
        Arc::clone(rendered)
    }
}

pub struct Selection {
    pack: Arc<Pack>,
    scope: String,
    candidates: Arc<Candidates>,
}

impl Selection {
    pub fn command(&self) -> &str {
        &self.pack.catalog.command
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedImage {
    pub revision: i64,
    pub pack: String,
    pub key: String,
    pub file: Arc<str>,
    pub content_type: &'static str,
    pub data: Arc<[u8]>,
}

struct Previous {
    path: Arc<str>,
    position: usize,
}

type Loaded = Result<Fetched, Error>;
type Picks = SieveCache<String, Previous>;
type Flights = SingleFlight<Key, Loaded>;
type Packs = HashMap<String, Arc<Pack>>;
pub type Clock = Box<dyn Fn() -> Instant + Send + Sync>;
pub type Picker = fn(usize) -> usize;

struct Shared {
    db: Arc<StateDb>,
    cache: Mutex<ImageCache>,
    packs: RwLock<Packs>,
}

pub struct Store {
    shared: Arc<Shared>,
    epoch: Instant,
    stat_interval_ms: u64,
    observer: Option<Arc<dyn Observer>>,
    reload: tokio::sync::Mutex<()>,
    generations: AtomicU64,
    picks: Mutex<Picks>,
    flights: Flights,
    clock: Clock,
    picker: Picker,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn random_below(len: usize) -> usize {
    let bound = u64::try_from(len).unwrap_or(u64::MAX).max(1);
    usize::try_from(RandomState::new().hash_one(len) % bound).unwrap_or_default()
}

#[derive(Clone)]
struct Fetch {
    pack: Arc<Pack>,
    key: Key,
    path: CachePath,
    admit: Admit,
    started: Instant,
}

impl Fetch {
    fn new(pack: Arc<Pack>, file: usize, path: CachePath, admit: Admit) -> Self {
        let key = Key {
            generation: pack.generation,
            file,
        };
        Self {
            pack,
            key,
            path,
            admit,
            started: Instant::now(),
        }
    }
}

#[derive(Clone)]
struct Fetched {
    image: Image,
    stored: bool,
    cached: bool,
}

impl Store {
    pub fn new(db: Arc<StateDb>, settings: Settings, observer: Option<Arc<dyn Observer>>) -> Self {
        let stat_interval_ms =
            u64::try_from(settings.stat_interval.as_millis()).unwrap_or(u64::MAX);
        Self {
            shared: Arc::new(Shared {
                db,
                cache: Mutex::new(ImageCache::new(
                    settings.max_cache_bytes,
                    settings.max_cache_entries,
                    observer.clone(),
                )),
                packs: RwLock::new(HashMap::new()),
            }),
            epoch: Instant::now(),
            stat_interval_ms,
            observer,
            reload: tokio::sync::Mutex::new(()),
            generations: AtomicU64::new(0),
            picks: Mutex::new(SieveCache::new(Limits::entries(MAX_REMEMBERED_PICKS))),
            flights: SingleFlight::new(),
            clock: Box::new(Instant::now),
            picker: random_below,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_picker(mut self, picker: Picker) -> Self {
        self.picker = picker;
        self
    }

    #[cfg(test)]
    pub fn flights_len(&self) -> usize {
        self.flights.len()
    }

    pub fn stats(&self) -> super::cache::StatsSnapshot {
        locked(&self.shared.cache).snapshot()
    }

    pub async fn prepare(&self, pack: &str, query: &str) -> Result<Selection, Error> {
        let pack = self.pack(pack).await?;
        let token = normalize_token(query);
        let (scope, candidates) = pack.catalog.resolve(&token).ok_or(Error::NotFound)?;
        let scope = match scope {
            Scope::All => "*".to_owned(),
            Scope::Category(index) => format!("cat:{}", pack.catalog.categories[index].name),
            Scope::Key(token) => format!("key:{token}"),
        };
        let candidates = Arc::clone(candidates);
        Ok(Selection {
            pack,
            scope,
            candidates,
        })
    }

    pub async fn select(&self, selection: &Selection, room: &str) -> Result<SelectedImage, Error> {
        let pack = &selection.pack;
        let chosen = match selection.candidates.items.as_ref() {
            [only] => *only,
            _ => self.pick(selection, room),
        };
        let catalog = &pack.catalog;
        let item = &catalog.items[chosen];
        let fetched = match self
            .image(&Fetch::new(
                Arc::clone(pack),
                item.file,
                CachePath::Request,
                Admit::EvictingOlder,
            ))
            .await
        {
            Ok(fetched) => fetched,
            Err(Error::MissingBlob) => {
                self.invalidate_pack(&pack.name);
                return Err(Error::MissingBlob);
            }
            Err(error) => return Err(error),
        };
        Ok(SelectedImage {
            revision: pack.revision,
            pack: pack.name.clone(),
            key: item.key.clone(),
            file: Arc::clone(&catalog.files[item.file].path),
            content_type: fetched.image.content_type,
            data: fetched.image.data,
        })
    }

    pub(super) async fn rendered_catalog(
        &self,
        pack: &str,
        rate_limit: usize,
    ) -> Result<Arc<str>, Error> {
        Ok(self.pack(pack).await?.rendered_catalog(rate_limit))
    }

    pub(super) async fn rendered_category(
        &self,
        pack: &str,
        query: &str,
    ) -> Result<Option<Arc<str>>, Error> {
        Ok(self.pack(pack).await?.catalog.rendered_category(query))
    }

    pub(super) async fn unknown_context(&self, pack: &str) -> Option<(String, Arc<str>)> {
        let pack = self.pack(pack).await.ok()?;
        Some((
            pack.catalog.command.clone(),
            pack.catalog.category_inline_arc(),
        ))
    }

    pub async fn warm(
        &self,
        pack: &str,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<usize, Error> {
        for attempt in 0..2 {
            match self.warm_once(pack, stop, deadline).await {
                Err(Error::MissingBlob) if attempt == 0 => self.invalidate_pack(pack.trim()),
                other => return other,
            }
        }
        Err(Error::MissingBlob)
    }

    async fn warm_once(
        &self,
        pack: &str,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<usize, Error> {
        let pack = match self.pack(pack).await {
            Ok(pack) => pack,
            Err(Error::PackNotFound(_)) => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut warmed = 0;
        for file in 0..pack.catalog.files.len() {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Err(Error::Interrupted);
            }
            if locked(&self.shared.cache).is_full() {
                break;
            }
            let fetch = Fetch::new(
                Arc::clone(&pack),
                file,
                CachePath::Prewarm,
                Admit::OnlyIfRoom,
            );
            if self.image(&fetch).await?.stored {
                warmed += 1;
            }
        }
        Ok(warmed)
    }

    fn pick(&self, selection: &Selection, room: &str) -> usize {
        let pack = &selection.pack;
        let catalog = &pack.catalog;
        let candidates = &selection.candidates;
        let items = &candidates.items;
        let repeated = candidates.repeated_ranks(catalog);
        let scope = format!("{}\0{room}\0{}", pack.name, selection.scope);
        let mut picks = locked(&self.picks);
        let mut last = picks.get(&scope);
        let position = match last {
            None => None,
            Some(previous)
                if items
                    .get(previous.position)
                    .is_some_and(|&item| catalog.path(item) == &previous.path) =>
            {
                Some(previous.position)
            }
            Some(_) => {
                drop(picks);
                let order = candidates.positions_by_path(catalog);
                picks = locked(&self.picks);
                last = picks.get(&scope);
                last.and_then(|previous| {
                    let index = order
                        .binary_search_by(|&i| catalog.path(items[i]).cmp(&previous.path))
                        .ok()?;
                    Some(order[index])
                })
            }
        };
        let skips = last
            .and_then(|previous| repeated.get(&previous.path))
            .map_or(position.as_slice(), Vec::as_slice);
        let position = if last.is_none() || skips.len() == items.len() {
            (self.picker)(items.len())
        } else {
            let eligible = items.len() - skips.len();
            let rank = (self.picker)(eligible);
            if rank < eligible {
                rank + skips.partition_point(|&before| before <= rank)
            } else {
                0
            }
        };
        let chosen = items[position];
        let path = Arc::clone(catalog.path(chosen));
        let _ = picks.insert(scope, Previous { path, position });
        chosen
    }
}

impl Shared {
    async fn load(&self, fetch: &Fetch) -> Loaded {
        let cached = locked(&self.cache).peek(fetch.key);
        if let Some(image) = cached {
            return Ok(Fetched {
                image,
                stored: true,
                cached: true,
            });
        }
        let entry = &fetch.pack.catalog.files[fetch.key.file];
        let image = self
            .read_blob(entry.blob_sha256, entry.content_type)
            .await?;
        let stored = self.store_current(fetch, image.clone());
        Ok(Fetched {
            image,
            stored,
            cached: false,
        })
    }

    async fn read_blob(
        &self,
        sha256: [u8; 32],
        content_type: &'static str,
    ) -> Result<Image, Error> {
        self.db
            .read(move |connection| read_blob_row(connection, &sha256, content_type))
            .await
    }

    fn store_current(&self, fetch: &Fetch, image: Image) -> bool {
        let packs = self.packs.read().unwrap_or_else(PoisonError::into_inner);
        let current = packs
            .get(&fetch.pack.name)
            .is_some_and(|current| current.generation == fetch.key.generation);
        current && locked(&self.cache).store(fetch.key, image, fetch.admit)
    }
}

impl Store {
    fn observe(&self, path: CachePath, outcome: LoadOutcome, started: Instant) {
        if let Some(observer) = &self.observer {
            observer.observe_emoticon_load(path, outcome, started.elapsed());
        }
    }

    async fn image(&self, fetch: &Fetch) -> Loaded {
        let found = locked(&self.shared.cache).lookup(fetch.key, fetch.path);
        if let Some(image) = found {
            self.observe(fetch.path, LoadOutcome::Hit, fetch.started);
            return Ok(Fetched {
                image,
                stored: true,
                cached: true,
            });
        }
        let (result, led) = match self
            .flights
            .run(fetch.key, FlightOptions::detach(), || {
                let shared = Arc::clone(&self.shared);
                let fetch = fetch.clone();
                async move { shared.load(&fetch).await }
            })
            .await
        {
            Ok(outcome) => (outcome.value, !outcome.coalesced),
            Err(error) => (
                Err(Error::Storage(format!("emoticon flight: {error}"))),
                false,
            ),
        };
        self.settle(fetch, result, led)
    }

    fn settle(&self, fetch: &Fetch, result: Loaded, led: bool) -> Loaded {
        let outcome = match &result {
            Err(_) => LoadOutcome::Error,
            Ok(fetched) if led && fetched.cached => LoadOutcome::Hit,
            Ok(_) if led => LoadOutcome::Loaded,
            Ok(_) => LoadOutcome::Coalesced,
        };
        self.observe(fetch.path, outcome, fetch.started);
        let mut fetched = result?;
        let retry = outcome == LoadOutcome::Coalesced && fetch.admit == Admit::EvictingOlder;
        if retry && !fetched.stored {
            fetched.stored = self.shared.store_current(fetch, fetched.image.clone());
        }
        Ok(fetched)
    }

    fn invalidate_pack(&self, name: &str) {
        if let Some(pack) = self.current(name) {
            pack.checked_at_ms.store(0, Ordering::Relaxed);
        }
    }

    fn now_ms(&self) -> u64 {
        let now = (self.clock)();
        u64::try_from(now.saturating_duration_since(self.epoch).as_millis())
            .unwrap_or(u64::MAX - 1)
            .saturating_add(1)
    }

    async fn pack(&self, raw: &str) -> Result<Arc<Pack>, Error> {
        let name = raw.trim();
        if !is_safe_pack_name(name) {
            return Err(Error::PackNotFound(raw.to_owned()));
        }
        let now_ms = self.now_ms();
        if let Some(pack) = self.fresh(name, now_ms) {
            return Ok(pack);
        }
        if let Some(revision) = self.read_revision(name).await?
            && let Some(pack) = self.cached(name, revision)
        {
            pack.checked_at_ms.store(now_ms, Ordering::Relaxed);
            return Ok(pack);
        }
        self.reload(name).await
    }

    fn current(&self, name: &str) -> Option<Arc<Pack>> {
        let packs = self
            .shared
            .packs
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        packs.get(name).cloned()
    }

    fn fresh(&self, name: &str, now_ms: u64) -> Option<Arc<Pack>> {
        if self.stat_interval_ms == 0 {
            return None;
        }
        let pack = self.current(name)?;
        let checked = pack.checked_at_ms.load(Ordering::Relaxed);
        if checked == 0 {
            return None;
        }
        now_ms
            .checked_sub(checked)
            .is_some_and(|elapsed| elapsed < self.stat_interval_ms)
            .then_some(pack)
    }

    fn cached(&self, name: &str, revision: i64) -> Option<Arc<Pack>> {
        self.current(name).filter(|pack| pack.revision == revision)
    }

    async fn read_revision(&self, name: &str) -> Result<Option<i64>, Error> {
        let pack_name = name.to_owned();
        self.shared
            .db
            .read(move |connection| {
                connection
                    .prepare_cached(READ_PACK_REVISION_SQL)
                    .map_err(|error| db_error("prepare emoticon revision query", &error))?
                    .query_row([pack_name], |row| row.get(0))
                    .optional()
                    .map_err(|error| db_error("read emoticon revision", &error))
            })
            .await
    }

    async fn reload(&self, name: &str) -> Result<Arc<Pack>, Error> {
        let _serial = self.reload.lock().await;
        let Some(revision) = self.read_revision(name).await? else {
            self.replace(name, None);
            return Err(Error::PackNotFound(name.to_owned()));
        };
        if let Some(pack) = self.cached(name, revision) {
            pack.checked_at_ms.store(self.now_ms(), Ordering::Relaxed);
            return Ok(pack);
        }
        match self.load_pack(name).await {
            Ok(pack) => {
                let pack = Arc::new(pack);
                self.replace(name, Some(Arc::clone(&pack)));
                Ok(pack)
            }
            Err(error) => {
                self.replace(name, None);
                Err(error)
            }
        }
    }

    fn replace(&self, name: &str, pack: Option<Arc<Pack>>) {
        let mut packs = self
            .shared
            .packs
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let previous = match pack {
            Some(pack) => packs.insert(name.to_owned(), pack),
            None => packs.remove(name),
        };
        if let Some(previous) = previous {
            locked(&self.shared.cache).evict_generation(previous.generation);
            self.flights
                .retain(|key| key.generation != previous.generation);
        }
    }

    async fn load_pack(&self, name: &str) -> Result<Pack, Error> {
        let pack_name = name.to_owned();
        let (command, revision, categories, items) = self
            .shared
            .db
            .read(move |connection| read_pack_snapshot(connection, &pack_name))
            .await?;
        let catalog = Catalog::compile_records(&command, &categories, &items)?;
        Ok(Pack {
            name: name.to_owned(),
            generation: self.generations.fetch_add(1, Ordering::Relaxed) + 1,
            revision,
            checked_at_ms: AtomicU64::new(self.now_ms()),
            catalog,
            rendered_catalog: OnceLock::new(),
        })
    }
}

type PackSnapshot = (String, i64, Vec<CategoryRecord>, Vec<ItemRecord>);
type ItemRow = (String, i64, String, String, Vec<u8>);

fn read_pack_snapshot(
    connection: &sqlitedb::rusqlite::Connection,
    name: &str,
) -> Result<PackSnapshot, Error> {
    let tx = connection
        .unchecked_transaction()
        .map_err(|error| db_error("begin emoticon snapshot", &error))?;
    let snapshot = read_pack_rows(&tx, name);
    let _ = tx.rollback();
    snapshot
}

fn read_pack_rows(
    connection: &sqlitedb::rusqlite::Connection,
    name: &str,
) -> Result<PackSnapshot, Error> {
    let pack: Option<(String, i64)> = connection
        .prepare_cached(READ_PACK_SQL)
        .map_err(|error| db_error("prepare emoticon pack query", &error))?
        .query_row([name], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(|error| db_error("read emoticon pack", &error))?;
    let Some((command, revision)) = pack else {
        return Err(Error::PackNotFound(name.to_owned()));
    };
    let categories = read_categories(connection, name)?;
    let items = read_items(connection, name)?;
    Ok((command, revision, categories, items))
}

fn read_categories(
    connection: &sqlitedb::rusqlite::Connection,
    name: &str,
) -> Result<Vec<CategoryRecord>, Error> {
    let mut statement = connection
        .prepare_cached(READ_CATEGORIES_SQL)
        .map_err(|error| db_error("prepare emoticon categories query", &error))?;
    let rows = statement
        .query_map([name], |row| {
            let category_name: String = row.get(1)?;
            let aliases_json: String = row.get(2)?;
            Ok((category_name, aliases_json))
        })
        .map_err(|error| db_error("read emoticon categories", &error))?;
    let mut categories = Vec::new();
    for row in rows {
        let (category_name, aliases_json) =
            row.map_err(|error| db_error("scan emoticon category", &error))?;
        let aliases: Vec<String> = serde_json::from_str(&aliases_json).map_err(|error| {
            Error::InvalidManifest(format!(
                "decode category aliases: {error}",
                error = Chain(&error)
            ))
        })?;
        categories.push(CategoryRecord {
            name: category_name,
            aliases,
        });
    }
    Ok(categories)
}

fn read_items(
    connection: &sqlitedb::rusqlite::Connection,
    name: &str,
) -> Result<Vec<ItemRecord>, Error> {
    let mut statement = connection
        .prepare_cached(READ_ITEMS_SQL)
        .map_err(|error| db_error("prepare emoticon items query", &error))?;
    let rows = statement
        .query_map([name], |row| {
            Ok((
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .map_err(|error| db_error("read emoticon items", &error))?;
    let mut items = Vec::new();
    for row in rows {
        let (key, category_pos, file, content_type, sha): ItemRow =
            row.map_err(|error| db_error("scan emoticon item", &error))?;
        let category_index = usize::try_from(category_pos).map_err(|_| {
            Error::InvalidManifest(format!("invalid category position {category_pos}"))
        })?;
        let content_type = parse_content_type(&content_type)?;
        let blob_sha256: [u8; 32] = sha
            .try_into()
            .map_err(|_| Error::InvalidManifest("invalid blob sha256 length".to_owned()))?;
        items.push(ItemRecord {
            key,
            category_index,
            file,
            content_type,
            blob_sha256,
        });
    }
    Ok(items)
}

fn read_blob_row(
    connection: &sqlitedb::rusqlite::Connection,
    sha256: &[u8; 32],
    content_type: &'static str,
) -> Result<Image, Error> {
    let data: Option<Vec<u8>> = connection
        .prepare_cached(READ_BLOB_SQL)
        .map_err(|error| db_error("prepare emoticon blob query", &error))?
        .query_row([sha256.as_slice()], |row| row.get(0))
        .optional()
        .map_err(|error| db_error("read emoticon blob", &error))?;
    let Some(data) = data else {
        return Err(Error::MissingBlob);
    };
    Ok(Image {
        content_type,
        data: data.into(),
    })
}

fn parse_content_type(raw: &str) -> Result<&'static str, Error> {
    match raw {
        "image/jpeg" => Ok("image/jpeg"),
        "image/png" => Ok("image/png"),
        "image/webp" => Ok("image/webp"),
        "image/gif" => Ok("image/gif"),
        "image/bmp" => Ok("image/bmp"),
        "image/x-icon" => Ok("image/x-icon"),
        _ => Err(Error::Storage(format!(
            "unsupported emoticon content type: {raw}"
        ))),
    }
}

fn db_error(context: &str, error: &sqlitedb::rusqlite::Error) -> Error {
    Error::Storage(format!("{context}: {error}", error = Chain(error)))
}
