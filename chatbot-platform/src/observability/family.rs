use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::text::{self, Family, Kind};

const DROPPED_SUFFIX: &str = "_dropped_series_total";
const DROPPED_HELP: &str = "Total series dropped because a cardinality or label limit was reached.";

pub(super) type Pair = (&'static str, &'static str);

type Marker<K> = PhantomData<fn(K)>;

pub(super) trait Label: Copy + 'static {
    const NAME: &'static str;
    const COUNT: usize;

    fn index(self) -> usize;

    fn value(index: usize) -> &'static str;
}

pub(super) trait Key: Copy {
    const COUNT: usize;

    fn index(self) -> usize;

    fn pairs(index: usize) -> Vec<Pair>;
}

impl<A: Label> Key for (A,) {
    const COUNT: usize = A::COUNT;

    fn index(self) -> usize {
        self.0.index()
    }

    fn pairs(index: usize) -> Vec<Pair> {
        vec![(A::NAME, A::value(index))]
    }
}

impl<A: Label, B: Label> Key for (A, B) {
    const COUNT: usize = A::COUNT * B::COUNT;

    fn index(self) -> usize {
        self.0.index() * B::COUNT + self.1.index()
    }

    fn pairs(index: usize) -> Vec<Pair> {
        vec![
            (A::NAME, A::value(index / B::COUNT)),
            (B::NAME, B::value(index % B::COUNT)),
        ]
    }
}

impl<A: Label, B: Label, C: Label> Key for (A, B, C) {
    const COUNT: usize = A::COUNT * B::COUNT * C::COUNT;

    fn index(self) -> usize {
        (self.0.index() * B::COUNT + self.1.index()) * C::COUNT + self.2.index()
    }

    fn pairs(index: usize) -> Vec<Pair> {
        let (rest, last) = (index / C::COUNT, index % C::COUNT);
        vec![
            (A::NAME, A::value(rest / B::COUNT)),
            (B::NAME, B::value(rest % B::COUNT)),
            (C::NAME, C::value(last)),
        ]
    }
}

pub(super) fn canonical_key(pairs: &[(&str, &str)]) -> String {
    let mut key = String::new();
    for (name, value) in pairs {
        for part in [
            &name.len().to_string(),
            ":",
            name,
            "=",
            &value.len().to_string(),
            ":",
            value,
            ";",
        ] {
            key.push_str(part);
        }
    }
    key
}

pub(super) fn dropped(out: &mut String, name: &str, count: u64) {
    let family = [name, DROPPED_SUFFIX].concat();
    text::header(out, &family, DROPPED_HELP, Kind::Counter);
    text::sample(out, &family, "", &count.to_string());
}

struct Series {
    labels: Box<[String]>,
    order: Box<[usize]>,
}

impl Series {
    fn of<K: Key>() -> Self {
        let pairs: Vec<Vec<Pair>> = (0..K::COUNT)
            .map(|index| {
                let mut pairs = K::pairs(index);
                pairs.sort_unstable_by_key(|(name, _)| *name);
                pairs
            })
            .collect();
        let keys: Vec<String> = pairs.iter().map(|pairs| canonical_key(pairs)).collect();
        let mut order: Vec<usize> = (0..K::COUNT).collect();
        order.sort_unstable_by(|left, right| keys[*left].cmp(&keys[*right]));
        Self {
            labels: pairs.iter().map(|pairs| text::labels(pairs)).collect(),
            order: order.into_boxed_slice(),
        }
    }
}

#[derive(Default)]
struct Slot {
    present: AtomicBool,
    value: AtomicU64,
}

pub(super) struct CounterVec<K> {
    family: Family,
    series: Series,
    slots: Box<[Slot]>,
    key: Marker<K>,
}

impl<K: Key> CounterVec<K> {
    pub fn new(name: &'static str, help: &'static str) -> Self {
        Self {
            family: Family::counter(name, help),
            series: Series::of::<K>(),
            slots: (0..K::COUNT).map(|_| Slot::default()).collect(),
            key: PhantomData,
        }
    }

    pub fn add(&self, key: K, delta: u64) {
        let slot = &self.slots[key.index()];
        slot.value.fetch_add(delta, Ordering::Relaxed);
        slot.present.store(true, Ordering::Relaxed);
    }

    pub fn write(&self, out: &mut String) {
        self.family.header(out);
        for &index in &self.series.order {
            let slot = &self.slots[index];
            if slot.present.load(Ordering::Relaxed) {
                let value = slot.value.load(Ordering::Relaxed).to_string();
                text::sample(out, self.family.name, &self.series.labels[index], &value);
            }
        }
        dropped(out, self.family.name, 0);
    }
}

pub(super) struct Histogram {
    bounds: &'static [f64],
    counts: Box<[AtomicU64]>,
    sum_bits: AtomicU64,
    total: AtomicU64,
}

impl Histogram {
    pub fn new(bounds: &'static [f64]) -> Self {
        Self {
            bounds,
            counts: bounds.iter().map(|_| AtomicU64::new(0)).collect(),
            sum_bits: AtomicU64::new(0.0_f64.to_bits()),
            total: AtomicU64::new(0),
        }
    }

    pub fn observe(&self, value: f64) {
        self.total.fetch_add(1, Ordering::Relaxed);
        let mut current = self.sum_bits.load(Ordering::Relaxed);
        while let Err(actual) = self.sum_bits.compare_exchange_weak(
            current,
            (f64::from_bits(current) + value).to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            current = actual;
        }
        if let Some(index) = self.bounds.iter().position(|bound| value <= *bound) {
            self.counts[index].fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn count(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    pub fn write(&self, out: &mut String, family: &Family) {
        family.header(out);
        self.write_series(out, family.name, "");
    }

    pub fn write_series(&self, out: &mut String, name: &str, labels: &str) {
        let bucket = [name, "_bucket"].concat();
        let mut running = 0_u64;
        for (bound, count) in self.bounds.iter().zip(&self.counts) {
            running += count.load(Ordering::Relaxed);
            let le = text::with_le(labels, &crate::numeric::format_g(*bound));
            text::sample(out, &bucket, &le, &running.to_string());
        }
        let total = self.total.load(Ordering::Relaxed).to_string();
        text::sample(out, &bucket, &text::with_le(labels, "+Inf"), &total);
        let sum = crate::numeric::format_g(f64::from_bits(self.sum_bits.load(Ordering::Relaxed)));
        text::sample(out, &[name, "_sum"].concat(), labels, &sum);
        text::sample(out, &[name, "_count"].concat(), labels, &total);
    }
}

struct HistogramSlot {
    present: AtomicBool,
    histogram: Histogram,
}

pub(super) struct HistogramVec<K> {
    family: Family,
    series: Series,
    slots: Box<[HistogramSlot]>,
    key: Marker<K>,
}

impl<K: Key> HistogramVec<K> {
    pub fn new(name: &'static str, help: &'static str, bounds: &'static [f64]) -> Self {
        Self {
            family: Family::histogram(name, help),
            series: Series::of::<K>(),
            slots: (0..K::COUNT)
                .map(|_| HistogramSlot {
                    present: AtomicBool::new(false),
                    histogram: Histogram::new(bounds),
                })
                .collect(),
            key: PhantomData,
        }
    }

    pub fn observe(&self, key: K, value: f64) {
        let slot = &self.slots[key.index()];
        slot.histogram.observe(value);
        slot.present.store(true, Ordering::Relaxed);
    }

    pub fn write(&self, out: &mut String) {
        self.family.header(out);
        for &index in &self.series.order {
            let slot = &self.slots[index];
            if slot.present.load(Ordering::Relaxed) {
                let labels = &self.series.labels[index];
                slot.histogram.write_series(out, self.family.name, labels);
            }
        }
        dropped(out, self.family.name, 0);
    }
}
