use std::cell::Cell;
use std::ops::RangeInclusive;

const FAST_NORMALIZE_UNITS_PER_BYTE: usize = 10;
const SLOW_NORMALIZE_UNITS_PER_BYTE: usize = 48;
const SLOW_NORMALIZE_UNITS_PER_WIDE_CHAR: usize = 1024;
const SCANNED_BYTES_PER_UNIT: usize = 8;
const HANGUL_SYLLABLES: RangeInclusive<char> = '\u{ac00}'..='\u{d7a3}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Exhausted;

#[derive(Debug)]
pub(super) struct Work {
    limit: usize,
    spent: Cell<usize>,
    exhausted: Cell<bool>,
}

impl Work {
    pub(super) const fn new(limit: usize) -> Self {
        Self {
            limit,
            spent: Cell::new(0),
            exhausted: Cell::new(false),
        }
    }

    pub(super) fn charge(&self, units: usize) -> Result<(), Exhausted> {
        let spent = self.spent.get().saturating_add(units);
        if self.exhausted.get() || spent > self.limit {
            self.exhausted.set(true);
            return Err(Exhausted);
        }
        self.spent.set(spent);
        Ok(())
    }

    pub(super) fn spend(&self, units: usize) {
        let spent = self.spent.get().saturating_add(units);
        self.spent.set(spent);
        if spent > self.limit {
            self.exhausted.set(true);
        }
    }

    pub(super) fn contains(&self, haystack: &str, needle: &str) -> Result<bool, Exhausted> {
        let position = haystack.find(needle);
        let scanned = position.map_or(haystack.len(), |start| start + needle.len());
        self.charge(scanned.div_ceil(SCANNED_BYTES_PER_UNIT))?;
        Ok(position.is_some())
    }

    pub(super) const fn is_exhausted(&self) -> bool {
        self.exhausted.get()
    }

    #[cfg(test)]
    pub(super) const fn spent(&self) -> usize {
        self.spent.get()
    }
}

pub(super) fn normalize_units(text: &str) -> usize {
    if text.is_ascii() {
        return text.len() * FAST_NORMALIZE_UNITS_PER_BYTE;
    }
    let mut wide_chars = 0;
    let mut fast = true;
    for value in text.chars().filter(|value| !value.is_ascii()) {
        wide_chars += 1;
        fast &= HANGUL_SYLLABLES.contains(&value);
    }
    if fast {
        text.len() * FAST_NORMALIZE_UNITS_PER_BYTE
    } else {
        text.len() * SLOW_NORMALIZE_UNITS_PER_BYTE + wide_chars * SLOW_NORMALIZE_UNITS_PER_WIDE_CHAR
    }
}
