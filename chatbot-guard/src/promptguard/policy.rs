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

    const fn index(self) -> usize {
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

    const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledPolicy {
    pub review_threshold: f64,
    pub block_threshold: f64,
    pub min_block_families: usize,
    segment_multipliers: [f64; 4],
    view_multipliers: [f64; 5],
}

pub struct PolicyInput<'p> {
    pub review_threshold: f64,
    pub block_threshold: f64,
    pub min_block_families: i64,
    pub segment_multipliers: &'p [(String, f64)],
    pub view_multipliers: &'p [(String, f64)],
}

impl CompiledPolicy {
    pub fn compile(input: &PolicyInput<'_>) -> Self {
        let block_threshold = if input.block_threshold > 0.0 {
            input.block_threshold
        } else {
            1.0
        };
        let review_threshold = if input.review_threshold > 0.0 {
            input.review_threshold
        } else if block_threshold <= 0.55 {
            block_threshold * 0.75
        } else {
            0.55
        };
        let mut segment_multipliers = [1.0; 4];
        for (name, value) in input.segment_multipliers {
            if let Some(kind) = SegmentKind::parse(name).filter(|_| *value > 0.0) {
                segment_multipliers[kind.index()] = *value;
            }
        }
        let mut view_multipliers = [1.0; 5];
        for (name, value) in input.view_multipliers {
            if let Some(view) = View::parse(name).filter(|_| *value > 0.0) {
                view_multipliers[view.index()] = *value;
            }
        }
        Self {
            review_threshold,
            block_threshold,
            min_block_families: usize::try_from(input.min_block_families)
                .ok()
                .filter(|families| *families > 0)
                .unwrap_or(2),
            segment_multipliers,
            view_multipliers,
        }
    }

    pub fn segment_multiplier(&self, kind: SegmentKind) -> f64 {
        Some(self.segment_multipliers[kind.index()])
            .filter(|value| *value > 0.0)
            .unwrap_or(1.0)
    }

    pub fn view_multiplier(&self, view: View) -> f64 {
        Some(self.view_multipliers[view.index()])
            .filter(|value| *value > 0.0)
            .unwrap_or(1.0)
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
