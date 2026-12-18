use super::class::CharSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Op {
    NoMatch,
    EmptyMatch,
    Literal,
    CharClass,
    AnyCharNotNl,
    AnyChar,
    BeginLine,
    EndLine,
    BeginText,
    EndText,
    WordBoundary,
    NoWordBoundary,
    Capture,
    Star,
    Plus,
    Quest,
    Repeat,
    Concat,
    Alternate,
    LeftParen,
    VerticalBar,
}

impl Op {
    pub const fn is_pseudo(self) -> bool {
        matches!(self, Self::LeftParen | Self::VerticalBar)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(u8);

impl Flags {
    pub const FOLD_CASE: Self = Self(1);
    pub const ONE_LINE: Self = Self(2);
    pub const DOT_NL: Self = Self(4);
    pub const NON_GREEDY: Self = Self(8);
    pub const WAS_DOLLAR: Self = Self(16);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn toggled(self, other: Self) -> Self {
        Self(self.0 ^ other.0)
    }

    pub const fn fold(self) -> bool {
        self.contains(Self::FOLD_CASE)
    }

    pub const fn set(self, other: Self, enabled: bool) -> Self {
        if enabled {
            self.with(other)
        } else {
            self.without(other)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub op: Op,
    pub flags: Flags,
    pub chars: Vec<char>,
    pub class: CharSet,
    pub min: u32,
    pub max: Option<u32>,
    pub cap: u32,
    pub subs: Vec<Self>,
}

impl Node {
    pub const fn new(op: Op, flags: Flags) -> Self {
        Self {
            op,
            flags,
            chars: Vec::new(),
            class: CharSet::empty(),
            min: 0,
            max: None,
            cap: 0,
            subs: Vec::new(),
        }
    }

    pub fn literal(chars: Vec<char>, flags: Flags) -> Self {
        Self {
            chars,
            ..Self::new(Op::Literal, flags)
        }
    }

    pub fn class(class: CharSet, flags: Flags) -> Self {
        Self {
            class,
            ..Self::new(Op::CharClass, flags)
        }
    }

    pub fn with_subs(op: Op, subs: Vec<Self>) -> Self {
        Self {
            subs,
            ..Self::new(op, Flags::default())
        }
    }

    pub const fn fold(&self) -> bool {
        self.flags.fold()
    }

    pub fn is_char_class(&self) -> bool {
        matches!(self.op, Op::CharClass | Op::AnyCharNotNl | Op::AnyChar)
            || (self.op == Op::Literal && self.chars.len() == 1)
    }

    pub fn first_sub(&self) -> Option<&Self> {
        self.subs.first()
    }

    pub fn equal(&self, other: &Self) -> bool {
        if self.op != other.op {
            return false;
        }
        match self.op {
            Op::EndText => {
                self.flags.contains(Flags::WAS_DOLLAR) == other.flags.contains(Flags::WAS_DOLLAR)
            }
            Op::Literal => self.chars == other.chars,
            Op::CharClass => self.class == other.class,
            Op::Alternate | Op::Concat => self.subs_equal(other),
            Op::Star | Op::Plus | Op::Quest => self.greedy_equal(other) && self.subs_equal(other),
            Op::Repeat => {
                self.greedy_equal(other)
                    && self.min == other.min
                    && self.max == other.max
                    && self.subs_equal(other)
            }
            Op::Capture => self.cap == other.cap && self.subs_equal(other),
            _ => true,
        }
    }

    const fn greedy_equal(&self, other: &Self) -> bool {
        self.flags.contains(Flags::NON_GREEDY) == other.flags.contains(Flags::NON_GREEDY)
    }

    fn subs_equal(&self, other: &Self) -> bool {
        self.subs.len() == other.subs.len()
            && self
                .subs
                .iter()
                .zip(&other.subs)
                .all(|(left, right)| left.equal(right))
    }

    pub fn height(&self) -> usize {
        let mut deepest = 0;
        let mut pending = vec![(self, 1_usize)];
        while let Some((node, depth)) = pending.pop() {
            deepest = deepest.max(depth);
            pending.extend(node.subs.iter().map(|sub| (sub, depth + 1)));
        }
        deepest
    }
}
