use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, OnceLock};

use chatbot_platform::plaintext::lower;

use super::error::Error;
use super::reply::{category_inline_list, format_category};
use super::root::clean_relative;
use super::summary::{CatalogSummary, CategorySummary, KeySummary};

const RESERVED_TOKENS: [&str; 6] = ["목록", "리스트", "카테고리", "분류", "도움", "사용법"];

pub fn normalize_token(raw: &str) -> String {
    lower(raw.trim())
}

pub fn is_reserved(raw: &str) -> bool {
    RESERVED_TOKENS.contains(&normalize_token(raw).as_str())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryRecord {
    pub name: String,
    pub aliases: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRecord {
    pub key: String,
    pub category_index: usize,
    pub file: String,
    pub content_type: &'static str,
    pub blob_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: Arc<str>,
    pub content_type: &'static str,
    pub blob_sha256: [u8; 32],
    repeated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub category: usize,
    pub file: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope<'a> {
    All,
    Category(usize),
    Key(&'a str),
}

type Resolved<'a> = (Scope<'a>, &'a Arc<Candidates>);
type ExcludedRanks = HashMap<Arc<str>, Vec<usize>>;

#[derive(Debug)]
pub struct Candidates {
    pub(super) items: Box<[usize]>,
    repeated_ranks: OnceLock<ExcludedRanks>,
    by_path: OnceLock<Box<[usize]>>,
}

impl Candidates {
    fn shared(items: Vec<usize>) -> Arc<Self> {
        Arc::new(Self {
            items: items.into_boxed_slice(),
            repeated_ranks: OnceLock::new(),
            by_path: OnceLock::new(),
        })
    }

    fn subset(items: Vec<usize>, parent: &Arc<Self>) -> Arc<Self> {
        if items.len() == parent.items.len() {
            Arc::clone(parent)
        } else {
            Self::shared(items)
        }
    }

    pub(super) fn repeated_ranks(&self, catalog: &Catalog) -> &ExcludedRanks {
        self.repeated_ranks
            .get_or_init(|| self.index_repeated_paths(catalog))
    }

    fn index_repeated_paths(&self, catalog: &Catalog) -> ExcludedRanks {
        let mut ranks = ExcludedRanks::new();
        if !catalog.has_repeats {
            return ranks;
        }
        for (position, &item) in self.items.iter().enumerate() {
            let file = &catalog.files[catalog.items[item].file];
            if file.repeated {
                let excluded = ranks.entry(Arc::clone(&file.path)).or_default();
                excluded.push(position - excluded.len());
            }
        }
        ranks
    }

    pub(super) fn positions_by_path(&self, catalog: &Catalog) -> &[usize] {
        self.by_path.get_or_init(|| {
            let mut order: Box<[usize]> = (0..self.items.len()).collect();
            order.sort_unstable_by_key(|&position| catalog.path(self.items[position]));
            order
        })
    }
}

#[derive(Debug)]
pub struct Catalog {
    pub command: String,
    pub categories: Vec<CategorySummary>,
    pub items: Vec<Item>,
    pub files: Vec<FileEntry>,
    has_repeats: bool,
    all: Arc<Candidates>,
    by_token: HashMap<String, usize>,
    items_by_category: Vec<Arc<Candidates>>,
    items_by_key: HashMap<String, Arc<Candidates>>,
    summary: CatalogSummary,
    rendered_categories: Vec<Arc<str>>,
    category_inline: Arc<str>,
}

impl Catalog {
    pub fn compile_records(
        command: &str,
        category_records: &[CategoryRecord],
        item_records: &[ItemRecord],
    ) -> Result<Self, Error> {
        let command = command.trim().to_owned();
        if command.is_empty() {
            return Err(invalid("command is required"));
        }
        if item_records.is_empty() {
            return Err(invalid("items must not be empty"));
        }
        let categories = Categories::index(category_records)?;
        let mut builder = Builder::new(categories);
        for (index, record) in item_records.iter().enumerate() {
            builder
                .add(record)
                .map_err(|detail| invalid(&format!("item[{index}]: {detail}")))?;
        }
        Ok(builder.finish(command))
    }

    pub(super) fn path(&self, item: usize) -> &Arc<str> {
        &self.files[self.items[item].file].path
    }

    pub const fn summary(&self) -> &CatalogSummary {
        &self.summary
    }

    pub fn rendered_category(&self, query: &str) -> Option<Arc<str>> {
        let index = self.category_index(query)?;
        self.rendered_categories.get(index).cloned()
    }

    pub fn category_inline_arc(&self) -> Arc<str> {
        Arc::clone(&self.category_inline)
    }

    fn category_index(&self, query: &str) -> Option<usize> {
        let token = normalize_token(query);
        if token.is_empty() {
            return None;
        }
        self.by_token.get(&token).copied()
    }

    pub(super) fn resolve(&self, token: &str) -> Option<Resolved<'_>> {
        if token.is_empty() {
            return Some((Scope::All, &self.all));
        }
        if let Some(&category) = self.by_token.get(token) {
            let group = &self.items_by_category[category];
            return (!group.items.is_empty()).then_some((Scope::Category(category), group));
        }
        self.items_by_key
            .get_key_value(token)
            .map(|(key, group)| (Scope::Key(key.as_str()), group))
    }
}

fn invalid(detail: &str) -> Error {
    Error::InvalidManifest(detail.to_owned())
}

struct Categories {
    names: Vec<String>,
    aliases: Vec<Vec<String>>,
    by_token: HashMap<String, usize>,
}

impl Categories {
    fn index(records: &[CategoryRecord]) -> Result<Self, Error> {
        let mut categories = Self {
            names: Vec::with_capacity(records.len()),
            aliases: Vec::with_capacity(records.len()),
            by_token: HashMap::new(),
        };
        for record in records {
            categories.add(record)?;
        }
        Ok(categories)
    }

    fn add(&mut self, record: &CategoryRecord) -> Result<(), Error> {
        let index = self.names.len();
        let name = record.name.trim().to_owned();
        let token = usable_token(&name)
            .ok_or_else(|| invalid(&format!("invalid category name {:?}", record.name)))?;
        if self.by_token.contains_key(&token) {
            return Err(invalid(&format!("duplicate category token {name:?}")));
        }
        let mut aliases = Vec::with_capacity(record.aliases.len());
        for alias in &record.aliases {
            let trimmed = alias.trim();
            let alias_token = usable_token(trimmed)
                .ok_or_else(|| invalid(&format!("invalid category alias {alias:?}")))?;
            if self.by_token.insert(alias_token, index).is_some() {
                return Err(invalid(&format!("duplicate category alias {alias:?}")));
            }
            aliases.push(trimmed.to_owned());
        }
        self.by_token.insert(token, index);
        self.names.push(name);
        self.aliases.push(aliases);
        Ok(())
    }
}

fn usable_token(raw: &str) -> Option<String> {
    let token = normalize_token(raw);
    (!token.is_empty() && !is_reserved(&token)).then_some(token)
}

type VariantKey = (usize, &'static str, [u8; 32]);

struct Builder {
    categories: Categories,
    items: Vec<Item>,
    files: Vec<FileEntry>,
    path_ids: HashMap<Arc<str>, usize>,
    variants: HashMap<VariantKey, usize>,
    items_by_key: HashMap<String, Vec<usize>>,
    owner_by_key: HashMap<String, KeySlot>,
    keys_by_category: Vec<Vec<KeySummary>>,
}

impl Builder {
    fn new(categories: Categories) -> Self {
        let count = categories.names.len();
        Self {
            categories,
            items: Vec::new(),
            files: Vec::new(),
            path_ids: HashMap::new(),
            variants: HashMap::new(),
            items_by_key: HashMap::new(),
            owner_by_key: HashMap::new(),
            keys_by_category: vec![Vec::new(); count],
        }
    }

    fn add(&mut self, record: &ItemRecord) -> Result<(), String> {
        let key = record.key.trim();
        let token = normalize_token(key);
        if token.is_empty() || is_reserved(&token) {
            return Err(format!("invalid key {:?}", record.key));
        }
        if self.categories.by_token.contains_key(&token) {
            return Err(format!("key {:?} collides with category", record.key));
        }
        let category = record.category_index;
        if category >= self.categories.names.len() {
            return Err(format!("unknown category index {category}"));
        }
        let file = self.file(record.file.trim(), record.content_type, record.blob_sha256)?;
        let slot = self.claim_key(&token, key, category)?;
        self.keys_by_category[category][slot.position].count += 1;
        let index = self.items.len();
        self.items.push(Item {
            key: key.to_owned(),
            category,
            file,
        });
        self.items_by_key.entry(token).or_default().push(index);
        Ok(())
    }

    fn claim_key(&mut self, token: &str, key: &str, category: usize) -> Result<KeySlot, String> {
        let keys = &mut self.keys_by_category[category];
        match self.owner_by_key.entry(token.to_owned()) {
            Entry::Occupied(owner) if owner.get().category != category => Err(format!(
                "key {key:?} spans categories {:?} and {:?}",
                self.categories.names[owner.get().category],
                self.categories.names[category]
            )),
            Entry::Occupied(owner) => Ok(*owner.get()),
            Entry::Vacant(vacant) => {
                keys.push(KeySummary {
                    key: key.to_owned(),
                    count: 0,
                });
                Ok(*vacant.insert(KeySlot {
                    category,
                    position: keys.len() - 1,
                }))
            }
        }
    }

    fn file(
        &mut self,
        raw: &str,
        content_type: &'static str,
        blob_sha256: [u8; 32],
    ) -> Result<usize, String> {
        let relative = clean_relative(raw).ok_or_else(|| format!("invalid file path {raw:?}"))?;
        let id = self.files.len();
        let (path, repeated) = if let Some(&first) = self.path_ids.get(relative.as_str()) {
            let original = &mut self.files[first];
            original.repeated = true;
            if original.content_type == content_type && original.blob_sha256 == blob_sha256 {
                return Ok(first);
            }
            match self.variants.entry((first, content_type, blob_sha256)) {
                Entry::Occupied(entry) => return Ok(*entry.get()),
                Entry::Vacant(entry) => {
                    entry.insert(id);
                }
            }
            (Arc::clone(&original.path), true)
        } else {
            let path: Arc<str> = relative.into();
            self.path_ids.insert(Arc::clone(&path), id);
            (path, false)
        };
        self.files.push(FileEntry {
            path,
            content_type,
            blob_sha256,
            repeated,
        });
        Ok(id)
    }

    fn category_candidates(&self, all: &Arc<Candidates>) -> Vec<Arc<Candidates>> {
        let mut groups = vec![Vec::new(); self.categories.names.len()];
        for (index, item) in self.items.iter().enumerate() {
            groups[item.category].push(index);
        }
        groups
            .into_iter()
            .map(|items| Candidates::subset(items, all))
            .collect()
    }

    fn finish(self, command: String) -> Catalog {
        let all = Candidates::shared((0..self.items.len()).collect());
        let items_by_category = self.category_candidates(&all);
        let items_by_key: HashMap<_, _> = self
            .items_by_key
            .into_iter()
            .map(|(key, items)| {
                let category = &items_by_category[self.items[items[0]].category];
                (key, Candidates::subset(items, category))
            })
            .collect();
        let categories: Vec<CategorySummary> = self
            .categories
            .names
            .into_iter()
            .zip(self.categories.aliases)
            .zip(self.keys_by_category)
            .zip(&items_by_category)
            .map(|(((name, aliases), keys), group)| CategorySummary {
                command: command.clone(),
                name,
                aliases,
                image_count: group.items.len(),
                keys,
            })
            .collect();
        let rendered_categories: Vec<Arc<str>> = categories
            .iter()
            .map(|category| Arc::from(format_category(category)))
            .collect();
        let category_inline: Arc<str> = Arc::from(category_inline_list(&categories));
        let summary = CatalogSummary {
            command: command.clone(),
            total_count: self.items.len(),
            key_count: items_by_key.len(),
            categories: categories.clone(),
        };
        Catalog {
            command,
            categories,
            all,
            has_repeats: self.path_ids.len() < self.items.len(),
            items: self.items,
            files: self.files,
            by_token: self.categories.by_token,
            items_by_category,
            items_by_key,
            summary,
            rendered_categories,
            category_inline,
        }
    }
}

#[derive(Clone, Copy)]
struct KeySlot {
    category: usize,
    position: usize,
}
