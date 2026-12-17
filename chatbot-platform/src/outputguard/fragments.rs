use super::work::{Exhausted, Work};

const GRAM_BYTES: usize = 8;
const FILTER_BITS_PER_GRAM: usize = 8;
const MIN_FILTER_BITS: usize = 1 << 10;
const GRAM_HASH_MULTIPLIER: u64 = 0x9e37_79b9_7f4a_7c15;

pub(super) struct Fragments {
    patterns: Vec<String>,
    grams: GramFilter,
}

impl Fragments {
    pub(super) fn new(patterns: Vec<String>) -> Self {
        let grams = GramFilter::new(&patterns);
        Self { patterns, grams }
    }

    pub(super) fn relates_to(&self, surface: &str, work: &Work) -> Result<bool, Exhausted> {
        for pattern in self
            .patterns
            .iter()
            .filter(|pattern| pattern.len() <= surface.len())
        {
            if work.contains(surface, pattern)? {
                return Ok(true);
            }
        }
        if !self.grams.may_occur_inside(surface.as_bytes()) {
            return Ok(false);
        }
        for pattern in self
            .patterns
            .iter()
            .filter(|pattern| pattern.len() > surface.len())
        {
            if work.contains(pattern, surface)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

struct GramFilter {
    bits: Vec<u64>,
    shift: u32,
}

impl GramFilter {
    fn new(patterns: &[String]) -> Self {
        let grams: usize = patterns
            .iter()
            .map(|pattern| pattern.len().saturating_sub(GRAM_BYTES - 1))
            .sum();
        let size = (grams * FILTER_BITS_PER_GRAM)
            .max(MIN_FILTER_BITS)
            .next_power_of_two();
        let mut filter = Self {
            bits: vec![0; size / 64],
            shift: u64::BITS - size.trailing_zeros(),
        };
        for window in patterns
            .iter()
            .flat_map(|pattern| pattern.as_bytes().windows(GRAM_BYTES))
        {
            let bit = filter.bit(window);
            filter.bits[bit / 64] |= 1 << (bit % 64);
        }
        filter
    }

    fn may_occur_inside(&self, bytes: &[u8]) -> bool {
        let Some(last) = bytes.len().checked_sub(GRAM_BYTES) else {
            return true;
        };
        (0..last).step_by(GRAM_BYTES).chain([last]).all(|start| {
            let bit = self.bit(&bytes[start..start + GRAM_BYTES]);
            self.bits[bit / 64] & (1 << (bit % 64)) != 0
        })
    }

    fn bit(&self, window: &[u8]) -> usize {
        let packed = window
            .iter()
            .fold(0, |packed: u64, &byte| (packed << 8) | u64::from(byte));
        usize::try_from(packed.wrapping_mul(GRAM_HASH_MULTIPLIER) >> self.shift).unwrap_or(0)
    }
}
