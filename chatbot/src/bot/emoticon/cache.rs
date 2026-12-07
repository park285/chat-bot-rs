use std::collections::HashMap;
use std::sync::Arc;

use super::{CachePath, Eviction, Lookup, Observer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub generation: u64,
    pub file: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub data: Arc<[u8]>,
    pub content_type: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatsSnapshot {
    pub hits: u64,
    pub misses: u64,
    pub evictions_count: u64,
    pub evictions_bytes: u64,
    pub entries: usize,
    pub bytes: usize,
}

struct Slot {
    key: Key,
    image: Image,
    visited: bool,
    prev: Option<usize>,
    next: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admit {
    EvictingOlder,
    OnlyIfRoom,
}

#[derive(Default)]
struct Evicted {
    bytes: u64,
    count: u64,
}

pub struct ImageCache {
    observer: Option<Arc<dyn Observer>>,
    max_bytes: usize,
    max_entries: usize,
    index: HashMap<Key, usize>,
    slots: Vec<Option<Slot>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    hand: Option<usize>,
    stats: StatsSnapshot,
}

impl ImageCache {
    pub fn new(max_bytes: usize, max_entries: usize, observer: Option<Arc<dyn Observer>>) -> Self {
        Self {
            observer,
            max_bytes: max_bytes.max(1),
            max_entries: max_entries.max(1),
            index: HashMap::new(),
            slots: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            hand: None,
            stats: StatsSnapshot::default(),
        }
    }

    pub fn lookup(&mut self, key: Key, path: CachePath) -> Option<Image> {
        let found = self.touch(key);
        let result = if found.is_some() {
            self.stats.hits += 1;
            Lookup::Hit
        } else {
            self.stats.misses += 1;
            Lookup::Miss
        };
        if let Some(observer) = &self.observer {
            observer.observe_emoticon_lookup(path, result);
        }
        found
    }

    pub fn peek(&mut self, key: Key) -> Option<Image> {
        self.touch(key)
    }

    fn touch(&mut self, key: Key) -> Option<Image> {
        let &slot_id = self.index.get(&key)?;
        let slot = self.slots[slot_id].as_mut()?;
        slot.visited = true;
        Some(slot.image.clone())
    }

    pub fn store(&mut self, key: Key, image: Image, admit: Admit) -> bool {
        let size = image.data.len();
        if size == 0 || size > self.max_bytes {
            return false;
        }
        if admit == Admit::OnlyIfRoom && !self.can_fit_without_eviction(key, size) {
            return false;
        }
        let replaced = self.remove(key);
        let evicted = if admit == Admit::EvictingOlder {
            self.evict_for(size)
        } else {
            Evicted::default()
        };
        let fits = self.bytes().saturating_add(size) <= self.max_bytes
            && self.index.len() < self.max_entries;
        if fits {
            self.push_head(key, image, size);
        }
        if let Some(observer) = &self.observer {
            if fits || replaced || evicted.bytes + evicted.count > 0 {
                observer.observe_emoticon_cache_state(self.index.len(), self.stats.bytes);
            }
            report_evictions(observer.as_ref(), &evicted);
        }
        fits
    }

    fn can_fit_without_eviction(&self, key: Key, incoming: usize) -> bool {
        let existing_bytes = self
            .index
            .get(&key)
            .and_then(|&slot_id| self.slots[slot_id].as_ref())
            .map_or(0, |slot| slot.image.data.len());
        let existing_count = usize::from(self.index.contains_key(&key));
        let next_bytes = self
            .bytes()
            .saturating_sub(existing_bytes)
            .saturating_add(incoming);
        let next_entries = self
            .index
            .len()
            .saturating_sub(existing_count)
            .saturating_add(1);
        next_bytes <= self.max_bytes && next_entries <= self.max_entries
    }

    fn push_head(&mut self, key: Key, image: Image, size: usize) {
        let old_head = self.head;
        let slot = Slot {
            key,
            image,
            visited: false,
            prev: None,
            next: old_head,
        };
        let slot_id = if let Some(reused) = self.free.pop() {
            self.slots[reused] = Some(slot);
            reused
        } else {
            let id = self.slots.len();
            self.slots.push(Some(slot));
            id
        };
        if let Some(prev_head) = old_head
            && let Some(node) = self.slots[prev_head].as_mut()
        {
            node.prev = Some(slot_id);
        } else {
            self.tail = Some(slot_id);
        }
        self.head = Some(slot_id);
        self.index.insert(key, slot_id);
        self.stats.bytes += size;
    }

    fn evict_for(&mut self, incoming: usize) -> Evicted {
        let mut evicted = Evicted::default();
        while !self.index.is_empty() {
            let over_bytes = self.bytes().saturating_add(incoming) > self.max_bytes;
            if !over_bytes && self.index.len() < self.max_entries {
                break;
            }
            let Some(victim) = self.next_victim() else {
                break;
            };
            self.remove_slot(victim);
            if over_bytes {
                evicted.bytes += 1;
            } else {
                evicted.count += 1;
            }
        }
        self.stats.evictions_bytes += evicted.bytes;
        self.stats.evictions_count += evicted.count;
        evicted
    }

    fn next_victim(&mut self) -> Option<usize> {
        let mut cursor = self.hand.or(self.tail)?;
        loop {
            let Some(slot) = self.slots[cursor].as_mut() else {
                self.hand = None;
                return None;
            };
            if !slot.visited {
                self.hand = slot.prev;
                return Some(cursor);
            }
            slot.visited = false;
            cursor = slot.prev.or(self.tail)?;
        }
    }

    fn remove(&mut self, key: Key) -> bool {
        let Some(slot_id) = self.index.get(&key).copied() else {
            return false;
        };
        self.remove_slot(slot_id);
        true
    }

    fn remove_slot(&mut self, slot_id: usize) {
        let Some(slot) = self.slots[slot_id].take() else {
            return;
        };
        self.index.remove(&slot.key);
        self.stats.bytes -= slot.image.data.len();
        if self.hand == Some(slot_id) {
            self.hand = slot.prev;
        }
        match slot.prev {
            Some(prev) => {
                if let Some(node) = self.slots[prev].as_mut() {
                    node.next = slot.next;
                }
            }
            None => self.head = slot.next,
        }
        match slot.next {
            Some(next) => {
                if let Some(node) = self.slots[next].as_mut() {
                    node.prev = slot.prev;
                }
            }
            None => self.tail = slot.prev,
        }
        self.free.push(slot_id);
    }

    pub fn evict_generation(&mut self, generation: u64) {
        let before = self.index.len();
        let stale: Vec<usize> = self
            .index
            .iter()
            .filter_map(|(key, &slot_id)| (key.generation == generation).then_some(slot_id))
            .collect();
        for slot_id in stale {
            self.remove_slot(slot_id);
        }
        if let Some(observer) = self
            .observer
            .as_ref()
            .filter(|_| before != self.index.len())
        {
            observer.observe_emoticon_cache_state(self.index.len(), self.stats.bytes);
        }
    }

    pub fn is_full(&self) -> bool {
        self.bytes() >= self.max_bytes || self.index.len() >= self.max_entries
    }

    const fn bytes(&self) -> usize {
        self.stats.bytes
    }

    pub fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            entries: self.index.len(),
            ..self.stats
        }
    }
}

fn report_evictions(observer: &dyn Observer, evicted: &Evicted) {
    for _ in 0..evicted.bytes {
        observer.observe_emoticon_eviction(Eviction::Bytes);
    }
    for _ in 0..evicted.count {
        observer.observe_emoticon_eviction(Eviction::Count);
    }
}
