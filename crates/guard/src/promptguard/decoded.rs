use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::guardtext::{
    DecodeStatus, RegionContext, RegionExpansion, RegionStep, RuleRegionDecoder, WorkUnits,
    prepare_rule_input, reading_needs_region_context, region_end_is_stable, rule_decode_inputs,
    rule_region_context,
};

use super::engine::Engine;
use super::evaluation::{EvaluationState, mark_incomplete};
use super::graph::{
    DecodedRegion, Path, PathNode, Readings, SourcePart, Thread, ViewGraph, build_view_graph,
    decode_source_parts, match_view_graph, materialize_path, path_key,
};
use super::policy::View;
use super::proof::{LiteralProof, ProofStates, ProofStep, ProofWords};
use super::segments::TextSegment;
use super::types::{Evaluation, Match};

#[cfg(test)]
mod tests;

type RuleBest = Vec<(usize, Vec<Match>)>;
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
    offset: usize,
    count: usize,
}

#[derive(Debug, Default)]
struct RuleEvidence {
    base: Vec<Match>,
    best: Vec<Match>,
    regions: Vec<Match>,
    last_region: Option<RegionHits>,
    graph: Vec<Match>,
    original: Option<Vec<Match>>,
    confirmed: Path,
    seen: HashSet<usize>,
    seen_paths: Vec<Rc<PathNode>>,
}

impl RuleEvidence {
    fn reset_root(&mut self) {
        self.regions.clear();
        self.last_region = None;
        self.graph.clear();
        self.original = None;
        self.confirmed = None;
        self.seen.clear();
        self.seen_paths.clear();
    }

    fn saturated(&self, max: usize) -> bool {
        self.graph.len() >= max || self.base.len() + self.regions.len().max(self.best.len()) >= max
    }

    fn commit_root(&mut self) {
        if self.graph.len() > self.base.len() + self.regions.len() {
            self.graph.drain(..self.base.len());
            std::mem::swap(&mut self.regions, &mut self.graph);
        }
        if self.regions.len() > self.best.len() {
            std::mem::swap(&mut self.best, &mut self.regions);
        }
    }

    fn commit_part(&mut self, max: usize) {
        let remaining = max.saturating_sub(self.base.len());
        let take = remaining.min(self.best.len());
        self.base.extend(self.best.drain(..take));
        self.best.clear();
    }

    fn record_region(&mut self, start: usize, matches: &[Match], max: usize) {
        if let Some(previous) = &self.last_region
            && previous.start == start
        {
            if matches.len() <= previous.count {
                return;
            }
            self.regions.truncate(previous.offset);
        }
        let remaining = max.saturating_sub(self.base.len() + self.regions.len());
        if remaining == 0 {
            return;
        }
        self.last_region = Some(RegionHits {
            start,
            offset: self.regions.len(),
            count: matches.len(),
        });
        self.regions
            .extend_from_slice(&matches[..remaining.min(matches.len())]);
    }
}

struct CoupledEvidence {
    best: RuleBest,
    status: DecodeStatus,
}

#[derive(Default)]
struct RegionMemo {
    observed: RuleBest,
    contextual: OnceCell<Vec<usize>>,
    coupled: HashMap<String, CoupledEvidence>,
    kept: HashMap<Vec<usize>, KeptReadings>,
}

impl RegionMemo {
    fn kept_readings(&mut self, expansion: &RegionExpansion, dropped: Vec<usize>) -> KeptReadings {
        let (readings, bytes) = self.kept.entry(dropped).or_insert_with_key(|dropped| {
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

struct DecodedRegions<'e> {
    engine: &'e Engine,
    rules: Vec<RuleEvidence>,
    decoder: RuleRegionDecoder,
    status: DecodeStatus,
    proof_steps: HashMap<(ProofStates, usize), ProofStep>,
    words: ProofWords,
    work: RegionWork,
    rule_matches: Cell<usize>,
}

impl Engine {
    pub fn evaluate_decoded_regions_parts(
        &self,
        parts: &[&str],
        mut base: Evaluation,
    ) -> (Evaluation, RegionWork) {
        let may = |candidate: &str| self.candidate_may_contribute(candidate);
        let mut prepared_parts = Vec::with_capacity(parts.len());
        let mut status = DecodeStatus::default();
        for part in parts {
            let (prepared, semantic) = prepare_rule_input(part, &may);
            status |= semantic.status;
            if !semantic.candidates.is_empty() {
                let segments = self.decoded_candidates(&base, &semantic, None);
                base = self.evaluate_segments_with_base(&base, &segments);
            }
            prepared_parts.push(prepared);
        }
        let mut scan = DecodedRegions {
            engine: self,
            rules: self.decode_evidence(base),
            decoder: RuleRegionDecoder::new(),
            status,
            proof_steps: HashMap::new(),
            words: ProofWords::new(),
            work: RegionWork::default(),
            rule_matches: Cell::new(0),
        };
        let mut memo = HashMap::new();
        for prepared in &prepared_parts {
            for root in rule_decode_inputs(prepared) {
                scan.evaluate_root(&root, &mut memo);
            }
            for rule in 0..scan.rules.len() {
                let max = scan.max(rule);
                scan.rules[rule].commit_part(max);
            }
        }
        scan.evaluation()
    }

    fn decode_evidence(&self, base: Evaluation) -> Vec<RuleEvidence> {
        let mut hits = base.hits.into_iter().peekable();
        self.rules
            .iter()
            .map(|rule| RuleEvidence {
                base: std::iter::from_fn(|| hits.next_if(|hit| hit.id == rule.id)).collect(),
                ..RuleEvidence::default()
            })
            .collect()
    }
}

impl<'e> DecodedRegions<'e> {
    fn max(&self, rule: usize) -> usize {
        self.engine.rules[rule].max_occurrences
    }

    fn evaluate_root(&mut self, root: &str, memo: &mut HashMap<usize, RegionMemo>) {
        for entry in &mut self.rules {
            entry.reset_root();
        }
        let regions = self.decode_root(root, memo);
        let match_graph = !regions.is_empty();
        let proof =
            (match_graph && self.engine.proof.is_active()).then(|| self.prove(root, &regions));
        let mut input = RootInput::new(root, regions);
        for rule in 0..self.rules.len() {
            let max = self.max(rule);
            let may_contribute = proof
                .as_ref()
                .is_none_or(|proof| proof.rule_may_contribute(rule));
            if match_graph && !self.rules[rule].saturated(max) && may_contribute {
                self.match_rule(&mut input, rule);
            }
            self.rules[rule].commit_root();
        }
    }

    fn prove(&mut self, root: &str, regions: &[DecodedRegion]) -> LiteralProof<'e> {
        let mut proof = self.engine.proof.proof();
        let mut position = 0;
        let mut fixed = None;
        for region in regions {
            if region.start > position {
                self.work.proof_visits += 1;
                proof.visit(&[&root[position..region.start]], Some(&mut self.words));
            }
            if !fixed.is_some_and(|(readings, state)| {
                Rc::ptr_eq(readings, &region.readings) && state == proof.states()
            }) {
                let before = proof.states();
                self.prove_region(&mut proof, root, region);
                fixed = (proof.states() == before).then_some((&region.readings, before));
            }
            position = region.end;
        }
        self.work.proof_visits += 1;
        proof.visit(&[&root[position..]], Some(&mut self.words));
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
        let step = proof.step(&values, &mut self.words);
        self.proof_steps.insert(key, step);
    }

    fn decode_root(
        &mut self,
        root: &str,
        memo: &mut HashMap<usize, RegionMemo>,
    ) -> Vec<DecodedRegion> {
        let mut regions = Vec::new();
        let mut position = 0;
        while let Some(step) = self.decoder.next_region(root, &mut position) {
            let entry = memo
                .entry(Rc::as_ptr(&step.expansion).addr())
                .or_insert_with(|| {
                    let segments: Vec<_> = step
                        .expansion
                        .observed
                        .iter()
                        .map(|value| TextSegment::plain(value))
                        .collect();
                    self.work.normalized_segments += segments.len() + 1;
                    RegionMemo {
                        observed: self.best_matches(&root[step.start..step.end], &segments),
                        ..RegionMemo::default()
                    }
                });
            self.record_best(step.start, &entry.observed);
            self.status |= step.expansion.status;
            if let Some(region) = self.filter_region(root, &step, entry) {
                regions.push(region);
            }
        }
        regions
    }

    fn best_matches(&self, text: &str, segments: &[TextSegment]) -> RuleBest {
        let original = TextSegment::plain(text);
        (0..self.rules.len())
            .filter_map(|rule| {
                self.rule_best(rule, &original, segments)
                    .map(|hits| (rule, hits))
            })
            .collect()
    }

    fn rule_best(
        &self,
        rule: usize,
        original: &TextSegment,
        segments: &[TextSegment],
    ) -> Option<Vec<Match>> {
        let remaining = self.max(rule).saturating_sub(self.rules[rule].base.len());
        if remaining == 0 {
            return None;
        }
        let mut skip = None;
        let mut best: Option<Vec<Match>> = None;
        for segment in segments {
            self.rule_matches.set(self.rule_matches.get() + 1);
            let mut matches = self.engine.rule_matches(rule, segment, remaining);
            if matches.is_empty() {
                continue;
            }
            let skip = *skip.get_or_insert_with(|| {
                self.rule_matches.set(self.rule_matches.get() + 1);
                self.engine.rule_matches(rule, original, remaining).len()
            });
            if matches.len().saturating_sub(skip) > best.as_ref().map_or(0, Vec::len) {
                matches.drain(..skip);
                best = Some(matches);
            }
        }
        best
    }

    fn record_best(&mut self, start: usize, best: &[(usize, Vec<Match>)]) {
        for (index, hits) in best {
            let max = self.max(*index);
            self.rules[*index].record_region(start, hits, max);
        }
    }

    fn filter_region(
        &mut self,
        root: &str,
        step: &RegionStep,
        memo: &mut RegionMemo,
    ) -> Option<DecodedRegion> {
        let readings = &step.expansion.readings;
        if readings.is_empty() {
            return None;
        }
        let dropped = if region_end_is_stable(root, step.end) {
            let candidates = memo.contextual.get_or_init(|| {
                readings
                    .iter()
                    .enumerate()
                    .filter(|(_, reading)| reading_needs_region_context(reading))
                    .map(|(index, _)| index)
                    .collect()
            });
            self.classify_readings(root, step, candidates.iter().copied(), &mut memo.coupled)
        } else {
            self.classify_readings(root, step, 0..readings.len(), &mut memo.coupled)
        };
        if dropped.len() == readings.len() {
            return None;
        }
        let (readings, bytes) = memo.kept_readings(&step.expansion, dropped);
        Some(DecodedRegion {
            start: step.start,
            end: step.end,
            readings,
            bytes,
            decoded_only: false,
        })
    }

    fn classify_readings(
        &mut self,
        root: &str,
        step: &RegionStep,
        candidates: impl ExactSizeIterator<Item = usize>,
        coupled: &mut HashMap<String, CoupledEvidence>,
    ) -> Vec<usize> {
        self.work.classified_readings += candidates.len();
        let mut dropped = Vec::new();
        let mut occurrence = None;
        for index in candidates {
            match rule_region_context(root, step.start, step.end, &step.expansion.readings[index]) {
                RegionContext::Unbounded => {
                    self.status |= DecodeStatus::BYTE_LIMIT;
                    dropped.push(index);
                }
                RegionContext::Coupled(context) if !context.is_empty() => {
                    occurrence.get_or_insert_with(|| self.decoder.grant_share(context.len()));
                    let evidence = coupled.entry(context).or_insert_with_key(|context| {
                        self.coupled_evidence(&root[step.start..step.end], context)
                    });
                    self.status |= evidence.status;
                    self.record_best(step.start, &evidence.best);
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

    fn coupled_evidence(&mut self, text: &str, context: &str) -> CoupledEvidence {
        let (mut segments, status) = self.engine.decoded_segments_with_raw(
            context,
            &Evaluation::default(),
            Some(&mut self.decoder),
        );
        segments.push(TextSegment::plain(context));
        self.work.coupled_decodes += 1;
        self.work.normalized_segments += segments.len() + 1;
        CoupledEvidence {
            best: self.best_matches(text, &segments),
            status,
        }
    }

    fn match_rule(&mut self, input: &mut RootInput<'_>, rule: usize) {
        let previous = self.decoder.grant_share(input.root.len());
        self.match_views(input, rule);
        self.decoder.restore_share(previous);
    }

    fn match_views(&mut self, input: &mut RootInput<'_>, rule: usize) {
        let compiled = &self.engine.rules[rule];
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
        for program in &self.engine.rules[rule].decode_programs {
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
        let matches = self
            .engine
            .rule_matches(rule, &TextSegment::plain(&witness), max);
        if self.rules[rule].original.is_none() {
            let original = self
                .engine
                .rule_matches(rule, &TextSegment::plain(root), max);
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
        for entry in self.rules {
            state.apply_hits(entry.base);
            state.apply_hits(entry.best);
        }
        let mut evaluation = state.evaluation(&self.engine.policy);
        mark_incomplete(&mut evaluation, self.status);
        let work = RegionWork {
            budget: self.decoder.charged(),
            rule_matches: self.rule_matches.get(),
            ..self.work
        };
        (evaluation, work)
    }
}
