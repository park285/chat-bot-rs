pub const REQUIRED_LITERAL_CAPACITY: usize = 512;

pub(super) const WORDS: usize = REQUIRED_LITERAL_CAPACITY / 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiteralSet([u64; WORDS]);

impl LiteralSet {
    pub(super) const fn add(&mut self, number: usize) {
        self.0[number / 64] |= 1 << (number % 64);
    }

    pub(super) fn union(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(other.0) {
            *word |= other;
        }
    }

    pub fn intersects(&self, mask: &Self) -> bool {
        self.0
            .iter()
            .zip(mask.0)
            .any(|(word, mask)| word & mask != 0)
    }
}
