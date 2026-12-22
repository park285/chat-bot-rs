use chatbot_platform::plaintext;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SegmentKind {
    Plain,
    Quote,
    Code,
    Config,
}

impl SegmentKind {
    pub const ALL: [Self; 4] = [Self::Plain, Self::Quote, Self::Code, Self::Config];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Quote => "quote",
            Self::Code => "code",
            Self::Config => "config",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let value = plaintext::lower(value.trim());
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub(super) const fn index(self) -> usize {
        self as usize
    }

    pub const fn bit(self) -> u8 {
        1 << self.index()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KindSet(u8);

impl KindSet {
    pub const fn with(self, kind: SegmentKind) -> Self {
        Self(self.0 | kind.bit())
    }

    pub const fn contains(self, kind: SegmentKind) -> bool {
        self.0 & kind.bit() != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn all() -> Self {
        SegmentKind::ALL
            .into_iter()
            .fold(Self::default(), Self::with)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum View {
    Raw,
    Norm,
    Joined,
    AggregateNorm,
    AggregateJoined,
}

impl View {
    pub const ALL: [Self; 5] = [
        Self::Raw,
        Self::Norm,
        Self::Joined,
        Self::AggregateNorm,
        Self::AggregateJoined,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Norm => "norm",
            Self::Joined => "joined",
            Self::AggregateNorm => "aggregate_norm",
            Self::AggregateJoined => "aggregate_joined",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let value = plaintext::lower(value.trim());
        if value.is_empty() {
            return Some(Self::Norm);
        }
        Self::ALL.into_iter().find(|view| view.as_str() == value)
    }

    pub const fn is_joined(self) -> bool {
        matches!(self, Self::Joined | Self::AggregateJoined)
    }

    pub(super) const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicy {
    pub review_threshold: f64,
    pub block_threshold: f64,
    pub min_block_families: usize,
    pub(super) segment_multipliers: [f64; 4],
    pub(super) view_multipliers: [f64; 5],
}

impl CompiledPolicy {
    pub const fn segment_multiplier(&self, kind: SegmentKind) -> f64 {
        self.segment_multipliers[kind.index()]
    }

    pub const fn view_multiplier(&self, view: View) -> f64 {
        self.view_multipliers[view.index()]
    }

    pub fn segment_entries(&self) -> Vec<(&'static str, f64)> {
        let mut entries: Vec<_> = SegmentKind::ALL
            .into_iter()
            .map(|kind| (kind.as_str(), self.segment_multipliers[kind.index()]))
            .collect();
        entries.sort_by_key(|entry| entry.0);
        entries
    }

    pub fn view_entries(&self) -> Vec<(&'static str, f64)> {
        let mut entries: Vec<_> = View::ALL
            .into_iter()
            .map(|view| (view.as_str(), self.view_multipliers[view.index()]))
            .collect();
        entries.sort_by_key(|entry| entry.0);
        entries
    }
}
