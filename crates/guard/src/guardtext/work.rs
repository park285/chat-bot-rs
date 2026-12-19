use std::collections::{HashMap, HashSet};

use super::decode::{DecodeStatus, SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES, Span};

pub(super) const MAX_PROTECTED_DECODE_TRIES: usize = 1 << 18;
pub(super) const MAX_PROTECTED_DECODE_BYTES: usize = 4 << 20;
pub(super) const MAX_PROTECTED_CONTEXT_BYTES: usize = 16 << 20;
pub(super) const REGION_CONTEXT_BYTES: usize = 1 << 20;
pub const SHARE_UNITS_PER_BYTE: usize = 8;
const SPAN_CONTEXT_BYTES: usize = 512;

pub type Contribute<'m> = &'m dyn Fn(&str) -> bool;
pub type EmbeddedMatcher<'m> = &'m dyn Fn(&str, usize, usize, &str) -> bool;
pub type OversizedMatcher<'m> = &'m dyn Fn(&str, &str, &[String]) -> bool;
pub type RegionEvidence<'v> = &'v mut dyn FnMut(usize, usize, &str);
pub type RegionVisitor<'v> = &'v mut dyn FnMut(super::regions::RuleDecodeRegion);
pub type FlatVisitor<'v> = &'v mut dyn FnMut(&[&str]) -> bool;

const fn accept_every_reading(_: &str) -> bool {
    true
}

pub(super) const EVERY_READING: Contribute<'static> = &accept_every_reading;

#[derive(Clone, Copy, Default)]
pub(super) struct Matchers<'m> {
    pub contribute: Option<Contribute<'m>>,
    pub embedded: Option<EmbeddedMatcher<'m>>,
    pub oversized: Option<OversizedMatcher<'m>>,
}

impl<'m> Matchers<'m> {
    pub fn contributing(contribute: Option<Contribute<'m>>) -> Self {
        Self {
            contribute,
            ..Self::default()
        }
    }

    pub fn accepts(&self, candidate: &str) -> bool {
        self.contribute
            .is_none_or(|contribute| contribute(candidate))
    }

    pub fn matches(&self, candidate: &str) -> bool {
        self.contribute
            .is_some_and(|contribute| contribute(candidate))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkUnits {
    pub tries: usize,
    pub decode_bytes: usize,
    pub context_bytes: usize,
}

impl WorkUnits {
    const NONE: Self = Self {
        tries: 0,
        decode_bytes: 0,
        context_bytes: 0,
    };

    const fn share(bytes: usize) -> Self {
        let units = bytes.saturating_mul(SHARE_UNITS_PER_BYTE);
        Self {
            tries: units,
            decode_bytes: units,
            context_bytes: units,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Share(WorkUnits);

pub(super) struct Work {
    pool: WorkUnits,
    own: WorkUnits,
    charged: WorkUnits,
    context_limit: usize,
    pub base64_memo: Option<HashMap<String, String>>,
    pub prefix_memo: Option<HashSet<String>>,
    pub region_interiors: bool,
    pub embedded_radius: usize,
}

impl Default for Work {
    fn default() -> Self {
        Self::with_context_limit(MAX_PROTECTED_CONTEXT_BYTES)
    }
}

impl Work {
    pub const fn with_context_limit(context_limit: usize) -> Self {
        Self {
            pool: WorkUnits::NONE,
            own: WorkUnits::NONE,
            charged: WorkUnits::NONE,
            context_limit,
            base64_memo: None,
            prefix_memo: None,
            region_interiors: false,
            embedded_radius: 0,
        }
    }

    pub fn with_embedded_radius(embedded_radius: usize) -> Self {
        Self {
            embedded_radius,
            ..Self::default()
        }
    }

    pub const fn grant(&mut self, bytes: usize) -> Share {
        Share(std::mem::replace(&mut self.own, WorkUnits::share(bytes)))
    }

    pub const fn restore(&mut self, previous: Share) {
        self.own = previous.0;
    }

    pub const fn charged(&self) -> WorkUnits {
        self.charged
    }

    pub fn consume_decode(&mut self, status: &mut DecodeStatus, bytes: usize) -> bool {
        if self.own.tries > 0 && self.own.decode_bytes >= bytes {
            self.own.tries -= 1;
            self.own.decode_bytes -= bytes;
        } else if self.pool.tries < MAX_PROTECTED_DECODE_TRIES
            && self.pool.decode_bytes + bytes <= MAX_PROTECTED_DECODE_BYTES
        {
            self.pool.tries += 1;
            self.pool.decode_bytes += bytes;
        } else {
            *status |= DecodeStatus::SCAN_LIMIT;
            return false;
        }
        self.charged.tries += 1;
        self.charged.decode_bytes += bytes;
        true
    }

    pub fn consume_context(&mut self, status: &mut DecodeStatus, bytes: usize) -> bool {
        if self.own.context_bytes >= bytes {
            self.own.context_bytes -= bytes;
        } else if self.pool.context_bytes + bytes <= self.context_limit {
            self.pool.context_bytes += bytes;
        } else {
            *status |= DecodeStatus::BYTE_LIMIT;
            return false;
        }
        self.charged.context_bytes += bytes;
        true
    }

    pub fn seen_prefix(&self, prefix: &str) -> bool {
        self.prefix_memo
            .as_ref()
            .is_some_and(|memo| memo.contains(prefix))
    }

    pub fn remember_prefix(&mut self, prefix: &str) {
        if let Some(memo) = self.prefix_memo.as_mut() {
            memo.insert(prefix.to_owned());
        }
    }

    pub fn ensure_memos(&mut self) {
        self.base64_memo.get_or_insert_with(HashMap::new);
        self.prefix_memo.get_or_insert_with(HashSet::new);
    }
}

pub(super) struct Session<'m> {
    pub matchers: Matchers<'m>,
    pub work: Work,
    pub status: DecodeStatus,
}

impl<'m> Session<'m> {
    pub fn new(matchers: Matchers<'m>, work: Work) -> Self {
        Self {
            matchers,
            work,
            status: DecodeStatus::default(),
        }
    }

    pub const fn complete(&self) -> bool {
        self.status.is_complete()
    }

    pub fn consume_decode(&mut self, bytes: usize) -> bool {
        self.work.consume_decode(&mut self.status, bytes)
    }

    pub fn consume_context(&mut self, bytes: usize) -> bool {
        self.work.consume_context(&mut self.status, bytes)
    }

    pub fn merge(&mut self, status: DecodeStatus) {
        self.status |= status;
    }
}

type ContextWindows = (Box<[u8]>, Box<[u8]>);

#[derive(Default)]
pub(super) struct SpanContextSeen {
    enabled: bool,
    entries: HashMap<String, Vec<ContextWindows>>,
}

impl SpanContextSeen {
    pub fn for_input(input: &str) -> Self {
        Self {
            enabled: input.len() >= SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES,
            entries: HashMap::new(),
        }
    }

    pub fn duplicate(&mut self, text: &str, span: Span) -> bool {
        if !self.enabled {
            return false;
        }
        let bytes = text.as_bytes();
        let before = &bytes[span.start.saturating_sub(SPAN_CONTEXT_BYTES)..span.start];
        let after = &bytes[span.end..bytes.len().min(span.end + SPAN_CONTEXT_BYTES)];
        let entry = self.entries.entry(span.of(text).to_owned()).or_default();
        if entry
            .iter()
            .any(|(prior_before, prior_after)| **prior_before == *before && **prior_after == *after)
        {
            return true;
        }
        entry.push((before.into(), after.into()));
        false
    }
}
