use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::platform::guardtext::{
    DecodeStatus, RegionContext, RegionExpansion, RegionStep, RuleDecodeRegion, RuleRegionDecoder,
    Share, WorkUnits, has_independent_rule_regions, prepare_rule_input,
    reading_needs_region_context, region_end_is_stable, rule_decode_inputs, rule_region_context,
};

use super::evaluation::{EvaluationState, mark_incomplete};
use super::graph::{
    DecodedRegion, Path, PathNode, Readings, SourcePart, Thread, ViewGraph, build_view_graph,
    decode_source_parts, match_view_graph, materialize_path, path_key,
};
use super::policy::View;
use super::proof::{LiteralProof, ProofStates, ProofStep};
use super::scan::{Scan, Segments, partition, plain_segment};
use super::segments::TextSegment;
use super::types::{Evaluation, Match};

#[cfg(test)]
mod tests;

type RuleBest = Rc<[Option<Vec<Match>>]>;
type KeptReadings = (Readings, usize);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionWork {
    pub budget: WorkUnits,
    pub normalized_segments: usize,
    pub rule_matches: usize,
    pub classified_readings: usize,
    pub proof_visits: usize,
    pub coupled_decodes: usize,
    pub witness_paths: usize,
    pub graph_program_bytes: usize,
}

impl RegionWork {
    #[cfg(test)]
    pub const fn units(&self) -> usize {
        self.budget.tries
            + self.budget.decode_bytes
            + self.budget.context_bytes
            + self.normalized_segments
            + self.rule_matches
            + self.classified_readings
            + self.proof_visits
            + self.coupled_decodes
            + self.witness_paths
            + self.graph_program_bytes
    }
}

#[derive(Debug)]
struct RegionHits {
    start: usize,
    end: usize,
    hits: Vec<Match>,
}

#[derive(Debug, Default)]
struct RuleEvidence {
    base: Vec<Match>,
    best: Vec<Match>,
    regions: Vec<RegionHits>,
    graph: Vec<Match>,
    original: Option<Vec<Match>>,
    confirmed: Path,
    seen: HashSet<usize>,
    seen_paths: Vec<Rc<PathNode>>,
}

impl RuleEvidence {
    fn reset_root(&mut self) {
        self.regions.clear();
        self.graph.clear();
        self.original = None;
        self.confirmed = None;
        self.seen.clear();
        self.seen_paths.clear();
    }

    fn saturated(&self, max: usize) -> bool {
        let count = self.base.len()
            + self
                .regions
                .iter()
                .map(|region| region.hits.len())
                .sum::<usize>();
        count
            .max(self.graph.len())
            .max(self.base.len() + self.best.len())
            >= max
    }

    fn commit_root(&mut self, max: usize) {
        let remaining = max.saturating_sub(self.base.len());
        let mut matches: Vec<Match> = Vec::new();
        for region in &self.regions {
            let count = remaining
                .saturating_sub(matches.len())
                .min(region.hits.len());
            matches.extend_from_slice(&region.hits[..count]);
        }
        if self.graph.len() > self.base.len() + matches.len() {
            matches = self.graph[self.base.len()..].to_vec();
        }
        if matches.len() > self.best.len() {
            self.best = matches;
        }
    }

    fn commit_part(&mut self, max: usize) {
        let remaining = max.saturating_sub(self.base.len());
        let take = remaining.min(self.best.len());
        self.base.extend(self.best.drain(..take));
        self.best.clear();
    }

    fn record_region(&mut self, start: usize, end: usize, matches: &[Match]) {
        if let Some(region) = self
            .regions
            .iter_mut()
            .find(|region| region.start == start && region.end == end)
        {
            if matches.len() > region.hits.len() {
                region.hits = matches.to_vec();
            }
            return;
        }
        self.regions.push(RegionHits {
            start,
            end,
            hits: matches.to_vec(),
        });
    }
}

struct CoupledEvidence {
    best: RuleBest,
    status: DecodeStatus,
}

#[derive(Default)]
struct RegionMemo {
    observed: Option<RuleBest>,
    contextual: Option<Rc<[usize]>>,
    coupled: HashMap<String, Rc<CoupledEvidence>>,
    kept: HashMap<Vec<usize>, KeptReadings>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GraphExtent {
    Full,
    WithinShares,
}

struct RootInput<'r> {
    root: &'r str,
    regions: Vec<DecodedRegion>,
    graph_bytes: usize,
    within_share_bytes: Option<usize>,
    within_share_regions: Vec<DecodedRegion>,
    parts: OnceCell<Vec<SourcePart>>,
    within_share_parts: OnceCell<Vec<SourcePart>>,
    graphs: HashMap<(View, GraphExtent), ViewGraph>,
}

impl<'r> RootInput<'r> {
    fn new(root: &'r str, regions: Vec<DecodedRegion>) -> Self {
        let within_share = regions
            .iter()
            .any(|region| !region.within_share())
            .then(|| within_share_regions(&regions));
        let within_share_bytes = within_share.as_ref().map(|kept| {
            kept.iter().fold(root.len(), |bytes, region| {
                bytes + region.bytes - region.replaced_source_bytes()
            })
        });
        Self {
            root,
            graph_bytes: root.len() + regions.iter().map(|region| region.bytes).sum::<usize>(),
            within_share_bytes,
            within_share_regions: within_share.unwrap_or_default(),
            regions,
            parts: OnceCell::new(),
            within_share_parts: OnceCell::new(),
            graphs: HashMap::new(),
        }
    }

    fn graph(&mut self, view: View, extent: GraphExtent) -> &ViewGraph {
        let (root, regions, within) = (self.root, &self.regions, &self.within_share_regions);
        let parts = match extent {
            GraphExtent::Full => self
                .parts
                .get_or_init(|| decode_source_parts(root, regions)),
            GraphExtent::WithinShares => self
                .within_share_parts
                .get_or_init(|| decode_source_parts(root, within)),
        };
        self.graphs
            .entry((view, extent))
            .or_insert_with(|| build_view_graph(parts, view))
    }
}

fn within_share_regions(regions: &[DecodedRegion]) -> Vec<DecodedRegion> {
    regions
        .iter()
        .map(|region| {
            if region.within_share() {
                region.clone()
            } else {
                region.first_reading()
            }
        })
        .collect()
}

struct DecodedRegions<'s, 'e> {
    scan: &'s Scan<'e>,
    rules: Vec<RuleEvidence>,
    decoder: RuleRegionDecoder,
    status: DecodeStatus,
    memo: HashMap<String, RegionMemo>,
    proof_steps: HashMap<(ProofStates, usize), ProofStep>,
    work: RegionWork,
    rule_matches: Cell<usize>,
}

impl Scan<'_> {
    pub fn evaluate_decoded_regions_parts(
        &self,
        parts: &[&str],
        base: Evaluation,
    ) -> Option<(Evaluation, RegionWork)> {
        if !parts.iter().any(|part| has_independent_rule_regions(part)) {
            return None;
        }
        let may = |candidate: &str| self.candidate_may_contribute(candidate);
        let mut prepared_parts = Vec::with_capacity(parts.len());
        let mut status = DecodeStatus::default();
        let mut base = base;
        for part in parts {
            let (prepared, semantic) = prepare_rule_input(part, Some(&may));
            status |= semantic.status;
            if !semantic.candidates.is_empty() {
                let (mut scored, overflow) = partition(&semantic);
                scored.extend(self.blocking_overflow_segments(&base, &scored, &overflow));
                base = self.evaluate_segments_with_base(&base, &scored);
            }
            prepared_parts.push(prepared);
        }
        let mut scan = DecodedRegions {
            scan: self,
            rules: self.decode_evidence(&base),
            decoder: RuleRegionDecoder::new(),
            status,
            memo: HashMap::new(),
            proof_steps: HashMap::new(),
            work: RegionWork::default(),
            rule_matches: Cell::new(0),
        };
        for prepared in &prepared_parts {
            for root in rule_decode_inputs(prepared) {
                scan.evaluate_root(&root);
            }
            for rule in 0..scan.rules.len() {
                let max = scan.max(rule);
                scan.rules[rule].commit_part(max);
            }
        }
        Some(scan.evaluation())
    }

    fn decode_evidence(&self, base: &Evaluation) -> Vec<RuleEvidence> {
        let mut position = 0;
        self.engine
            .rules
            .iter()
            .map(|rule| {
                let start = position;
                while base.hits.get(position).is_some_and(|hit| hit.id == rule.id) {
                    position += 1;
                }
                RuleEvidence {
                    base: base.hits[start..position].to_vec(),
                    ..RuleEvidence::default()
                }
            })
            .collect()
    }
}

impl<'e> DecodedRegions<'_, 'e> {
    fn max(&self, rule: usize) -> usize {
        self.scan.engine.rules[rule].max_occurrences
    }

    fn evaluate_root(&mut self, root: &str) {
        for entry in &mut self.rules {
            entry.reset_root();
        }
        let regions = self.decode_root(root);
        let match_graph = !regions.is_empty();
        let proof =
            (match_graph && self.scan.engine.proof.is_active()).then(|| self.prove(root, &regions));
        let mut input = RootInput::new(root, regions);
        for rule in 0..self.rules.len() {
            let max = self.max(rule);
            let may_contribute = proof
                .as_ref()
                .is_none_or(|proof| proof.rule_may_contribute(rule));
            if match_graph && !self.rules[rule].saturated(max) && may_contribute {
                self.match_rule(&mut input, rule);
            }
            self.rules[rule].commit_root(max);
        }
    }

    fn prove(&mut self, root: &str, regions: &[DecodedRegion]) -> LiteralProof<'e> {
        let scan = self.scan;
        let mut proof = scan.engine.proof.proof();
        let mut position = 0;
        for region in regions {
            if region.start > position {
                self.work.proof_visits += 1;
                proof.visit(&[&root[position..region.start]], &scan.words);
            }
            self.prove_region(&mut proof, root, region);
            position = region.end;
        }
        self.work.proof_visits += 1;
        proof.visit(&[&root[position..]], &scan.words);
        proof
    }

    fn prove_region(&mut self, proof: &mut LiteralProof<'_>, root: &str, region: &DecodedRegion) {
        let key = (
            proof.states(),
            Rc::as_ptr(&region.readings).cast::<()>().addr(),
        );
        if let Some(step) = self.proof_steps.get(&key) {
            proof.apply(step);
            return;
        }
        self.work.proof_visits += 1;
        let mut values: Vec<&str> = Vec::with_capacity(region.readings.len() + 1);
        values.push(&root[region.start..region.end]);
        values.extend(region.readings.iter().map(AsRef::as_ref));
        let step = proof.step(&values, &self.scan.words);
        self.proof_steps.insert(key, step);
    }

    fn decode_root(&mut self, root: &str) -> Vec<DecodedRegion> {
        let mut regions = Vec::new();
        let mut position = 0;
        while let Some(step) = self.decoder.next_region(root, &mut position) {
            let text = &root[step.start..step.end];
            let observed = self.observed_best(text, &step.expansion);
            self.record_best((step.start, step.end), &observed);
            self.status |= step.expansion.status;
            if let Some(region) = self.filter_region(root, &step) {
                regions.push(region);
            }
        }
        regions
    }

    fn observed_best(&mut self, text: &str, expansion: &RegionExpansion) -> RuleBest {
        if let Some(best) = self.memo.get(text).and_then(|memo| memo.observed.clone()) {
            return best;
        }
        let segments: Segments = expansion
            .observed
            .iter()
            .map(|value| plain_segment(value))
            .collect();
        self.work.normalized_segments += segments.len() + 1;
        let best = self.best_matches(text, &segments);
        self.memo.entry(text.to_owned()).or_default().observed = Some(Rc::clone(&best));
        best
    }

    fn best_matches(&self, text: &str, segments: &[Rc<TextSegment>]) -> RuleBest {
        let original = plain_segment(text);
        (0..self.rules.len())
            .map(|rule| self.rule_best(rule, &original, segments))
            .collect()
    }

    fn rule_best(
        &self,
        rule: usize,
        original: &Rc<TextSegment>,
        segments: &[Rc<TextSegment>],
    ) -> Option<Vec<Match>> {
        let remaining = self.max(rule).saturating_sub(self.rules[rule].base.len());
        if remaining == 0 {
            return None;
        }
        let mut skip = None;
        let mut best: Option<Vec<Match>> = None;
        for segment in segments {
            self.rule_matches.set(self.rule_matches.get() + 1);
            let matches = self.scan.rule_matches(rule, segment, remaining);
            if matches.is_empty() {
                continue;
            }
            let skip = *skip.get_or_insert_with(|| {
                self.rule_matches.set(self.rule_matches.get() + 1);
                self.scan.rule_matches(rule, original, remaining).len()
            });
            let found = &matches[skip.min(matches.len())..];
            if found.len() > best.as_ref().map_or(0, Vec::len) {
                best = Some(found.to_vec());
            }
        }
        best
    }

    fn record_best(&mut self, (start, end): (usize, usize), best: &[Option<Vec<Match>>]) {
        for (entry, hits) in self.rules.iter_mut().zip(best) {
            if let Some(hits) = hits {
                entry.record_region(start, end, hits);
            }
        }
    }

    fn filter_region(&mut self, root: &str, step: &RegionStep) -> Option<DecodedRegion> {
        let text = &root[step.start..step.end];
        let readings = &step.expansion.readings;
        let candidates = if region_end_is_stable(root, step.end) {
            self.contextual_readings(text, readings)
        } else {
            (0..readings.len()).collect()
        };
        let dropped = self.classify_readings(root, step, &candidates);
        if dropped.len() == readings.len() {
            return None;
        }
        let (readings, bytes) = self.kept_readings(text, &step.expansion, dropped);
        Some(DecodedRegion {
            start: step.start,
            end: step.end,
            readings,
            bytes,
            decoded_only: false,
        })
    }

    fn contextual_readings(&mut self, text: &str, readings: &[Rc<str>]) -> Rc<[usize]> {
        let memo = self.memo.entry(text.to_owned()).or_default();
        let contextual = memo.contextual.get_or_insert_with(|| {
            readings
                .iter()
                .enumerate()
                .filter(|(_, reading)| reading_needs_region_context(reading))
                .map(|(index, _)| index)
                .collect()
        });
        Rc::clone(contextual)
    }

    fn classify_readings(
        &mut self,
        root: &str,
        step: &RegionStep,
        candidates: &[usize],
    ) -> Vec<usize> {
        self.work.classified_readings += candidates.len();
        let span = RuleDecodeRegion {
            start: step.start,
            end: step.end,
            readings: Vec::new(),
        };
        let mut dropped = Vec::new();
        let mut occurrence = None;
        for &index in candidates {
            match rule_region_context(root, &span, &step.expansion.readings[index]) {
                RegionContext::Unbounded => {
                    self.status |= DecodeStatus::BYTE_LIMIT;
                    dropped.push(index);
                }
                RegionContext::Coupled(context) if !context.is_empty() => {
                    self.observe_coupled_context(root, (&span, &mut occurrence), context);
                    dropped.push(index);
                }
                RegionContext::Coupled(_) | RegionContext::Independent => {}
            }
        }
        if let Some(previous) = occurrence {
            self.decoder.restore_share(previous);
        }
        dropped
    }

    fn kept_readings(
        &mut self,
        text: &str,
        expansion: &RegionExpansion,
        dropped: Vec<usize>,
    ) -> KeptReadings {
        let memo = self.memo.entry(text.to_owned()).or_default();
        let (readings, bytes) = memo.kept.entry(dropped).or_insert_with_key(|dropped| {
            let mut dropped = dropped.iter().peekable();
            let readings: Readings = expansion
                .readings
                .iter()
                .enumerate()
                .filter(|&(index, _)| dropped.next_if_eq(&&index).is_none())
                .map(|(_, reading)| Rc::clone(reading))
                .collect();
            let bytes = readings.iter().map(|reading| reading.len()).sum::<usize>();
            (readings, bytes)
        });
        (Rc::clone(readings), *bytes)
    }

    fn observe_coupled_context(
        &mut self,
        root: &str,
        (span, occurrence): (&RuleDecodeRegion, &mut Option<Share>),
        context: String,
    ) {
        if occurrence.is_none() {
            *occurrence = Some(self.decoder.grant_share(context.len()));
        }
        let evidence = self.coupled_evidence(&root[span.start..span.end], context);
        self.status |= evidence.status;
        self.record_best((span.start, span.end), &evidence.best);
    }

    fn coupled_evidence(&mut self, text: &str, context: String) -> Rc<CoupledEvidence> {
        if let Some(evidence) = self
            .memo
            .get(text)
            .and_then(|memo| memo.coupled.get(&context))
        {
            return Rc::clone(evidence);
        }
        let (mut segments, status) = self.scan.decoded_segments_with_raw(
            &context,
            &Evaluation::default(),
            Some(&mut self.decoder),
        );
        segments.push(plain_segment(&context));
        self.work.coupled_decodes += 1;
        self.work.normalized_segments += segments.len() + 1;
        let evidence = Rc::new(CoupledEvidence {
            best: self.best_matches(text, &segments),
            status,
        });
        self.memo
            .entry(text.to_owned())
            .or_default()
            .coupled
            .insert(context, Rc::clone(&evidence));
        evidence
    }

    fn match_rule(&mut self, input: &mut RootInput<'_>, rule: usize) {
        let previous = self.decoder.grant_share(input.root.len());
        self.match_views(input, rule);
        self.decoder.restore_share(previous);
    }

    fn match_views(&mut self, input: &mut RootInput<'_>, rule: usize) {
        let compiled = &self.scan.engine.rules[rule];
        let views: &[View] = if compiled.view == View::Raw {
            &[View::Raw, View::Norm]
        } else {
            &[compiled.view]
        };
        let root = input.root;
        for &view in views {
            let Some(extent) = self.graph_extent(input) else {
                return;
            };
            if self.match_programs(root, input.graph(view, extent), rule) {
                return;
            }
        }
    }

    fn graph_extent(&mut self, input: &RootInput<'_>) -> Option<GraphExtent> {
        let status = self.decoder.reserve_context(input.graph_bytes);
        self.status |= status;
        if status.is_complete() {
            return Some(GraphExtent::Full);
        }
        let bytes = input.within_share_bytes?;
        self.decoder
            .reserve_context(bytes)
            .is_complete()
            .then_some(GraphExtent::WithinShares)
    }

    fn match_programs(&mut self, root: &str, graph: &ViewGraph, rule: usize) -> bool {
        let scan = self.scan;
        for program in &scan.engine.rules[rule].decode_programs {
            self.work.graph_program_bytes += graph.bytes();
            match_view_graph(graph, program, &mut |thread| {
                self.observe_graph(root, rule, thread)
            });
            if self.rules[rule].saturated(self.max(rule)) {
                return true;
            }
        }
        false
    }

    fn observe_graph(&mut self, root: &str, rule: usize, thread: &Thread) -> bool {
        let max = self.max(rule);
        if self.rules[rule].saturated(max) {
            return true;
        }
        let Some(path) = thread.path.as_ref() else {
            return false;
        };
        let entry = &mut self.rules[rule];
        if !entry.seen.insert(path_key(&thread.path)) {
            return false;
        }
        entry.seen_paths.push(Rc::clone(path));
        self.work.witness_paths += 1;
        let status = self.decoder.reserve_context(2 * root.len());
        self.status |= status;
        if !status.is_complete() {
            return true;
        }
        self.confirm_witness(root, rule, thread)
    }

    fn confirm_witness(&mut self, root: &str, rule: usize, thread: &Thread) -> bool {
        let max = self.max(rule);
        let (witness, combined) = materialize_path(
            root,
            &thread.path,
            &self.rules[rule].confirmed,
            thread.start,
        );
        let matches = self.scan.rule_matches(rule, &plain_segment(&witness), max);
        if self.rules[rule].original.is_none() {
            let original = self.scan.rule_matches(rule, &plain_segment(root), max);
            self.rules[rule].original = Some(original);
        }
        let entry = &mut self.rules[rule];
        let original = entry.original.as_deref().unwrap_or_default();
        let same = matches.len() == original.len()
            && matches
                .iter()
                .zip(original)
                .all(|(left, right)| left.span == right.span);
        if same {
            return false;
        }
        if matches.len() > entry.graph.len() {
            entry.graph = matches;
            entry.confirmed = combined;
        }
        entry.saturated(max)
    }

    fn evaluation(self) -> (Evaluation, RegionWork) {
        let mut state = EvaluationState::default();
        for entry in &self.rules {
            state.apply_hits(&entry.base);
            state.apply_hits(&entry.best);
        }
        let mut evaluation = state.evaluation(&self.scan.engine.policy);
        mark_incomplete(&mut evaluation, self.status);
        let work = RegionWork {
            budget: self.decoder.charged(),
            rule_matches: self.rule_matches.get(),
            ..self.work
        };
        (evaluation, work)
    }
}
