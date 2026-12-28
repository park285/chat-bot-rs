use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::guardtext::{
    SHARE_UNITS_PER_BYTE, compose_jamo_sequences, is_space_separator_punct_or_symbol, is_wordish,
    normalize_fragment, sanitize_utf8,
};

use super::policy::View;
use super::program::{DecodeProgram, Inst, is_ascii_word, ranges_contain};

#[derive(Debug)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
    pub value: Rc<str>,
}

#[derive(Debug)]
pub struct PathNode {
    pub previous: Path,
    pub selection: Rc<Selection>,
}

pub type Path = Option<Rc<PathNode>>;

pub fn path_key(path: &Path) -> usize {
    path.as_ref().map_or(0, |node| Rc::as_ptr(node).addr())
}

#[derive(Debug)]
pub struct SourcePart {
    start: usize,
    end: usize,
    pub values: Vec<Rc<str>>,
    first_selected: usize,
    raws: OnceCell<Vec<String>>,
    fragments: OnceCell<Vec<String>>,
}

impl SourcePart {
    const fn new(start: usize, end: usize, values: Vec<Rc<str>>, first_selected: usize) -> Self {
        Self {
            start,
            end,
            values,
            first_selected,
            raws: OnceCell::new(),
            fragments: OnceCell::new(),
        }
    }

    fn view_texts(&self, view: View) -> &[String] {
        let raws = self.raws.get_or_init(|| {
            self.values
                .iter()
                .map(|value| compose_jamo_sequences(&sanitize_utf8(value.as_bytes())).into_owned())
                .collect()
        });
        if view == View::Raw {
            return raws;
        }
        self.fragments
            .get_or_init(|| raws.iter().map(|raw| normalize_fragment(raw)).collect())
    }
}

pub type Readings = Rc<[Rc<str>]>;

#[derive(Clone, Debug)]
pub struct DecodedRegion {
    pub start: usize,
    pub end: usize,
    pub readings: Readings,
    pub bytes: usize,
    pub decoded_only: bool,
}

impl DecodedRegion {
    pub const fn within_share(&self) -> bool {
        self.bytes <= SHARE_UNITS_PER_BYTE.saturating_mul(self.end - self.start)
    }

    pub const fn replaced_source_bytes(&self) -> usize {
        if self.decoded_only {
            self.end - self.start
        } else {
            0
        }
    }

    pub fn first_reading(&self) -> Self {
        let readings: Readings = self.readings.iter().take(1).cloned().collect();
        Self {
            start: self.start,
            end: self.end,
            bytes: readings.iter().map(|reading| reading.len()).sum(),
            readings,
            decoded_only: true,
        }
    }
}

pub fn decode_source_parts(input: &str, regions: &[DecodedRegion]) -> Vec<SourcePart> {
    let mut parts = Vec::with_capacity(2 * regions.len() + 1);
    let mut position = 0;
    for region in regions {
        if region.start > position {
            parts.push(SourcePart::new(
                position,
                region.start,
                vec![Rc::from(&input[position..region.start])],
                1,
            ));
        }
        let mut values: Vec<Rc<str>> = Vec::with_capacity(region.readings.len() + 1);
        if !region.decoded_only {
            values.push(Rc::from(&input[region.start..region.end]));
        }
        values.extend(region.readings.iter().cloned());
        let first_selected = usize::from(!region.decoded_only);
        parts.push(SourcePart::new(
            region.start,
            region.end,
            values,
            first_selected,
        ));
        position = region.end;
    }
    parts.push(SourcePart::new(
        position,
        input.len(),
        vec![Rc::from(&input[position..])],
        1,
    ));
    parts
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Joined {
    #[default]
    Nothing,
    Word,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct ViewState {
    started: bool,
    space: bool,
    joined: Joined,
    separators: u8,
}

fn graph_view_text(text: &str, view: View, mut state: ViewState) -> (String, ViewState) {
    if view == View::Raw {
        return (text.to_owned(), state);
    }
    let mut output = String::with_capacity(text.len() + 1);
    for value in text.chars() {
        if value == ' ' {
            state.space = state.started;
            continue;
        }
        if state.space {
            write_graph_view_char(&mut output, &mut state, view, ' ');
            state.space = false;
        }
        write_graph_view_char(&mut output, &mut state, view, value);
        state.started = true;
    }
    (output, state)
}

fn write_graph_view_char(output: &mut String, state: &mut ViewState, view: View, value: char) {
    if !view.is_joined() {
        output.push(value);
        return;
    }
    if is_space_separator_punct_or_symbol(value) {
        state.separators = (state.separators + 1).min(5);
        return;
    }
    let word = is_wordish(value);
    let separate = match state.joined {
        Joined::Nothing => false,
        Joined::Word => !word || state.separators > 4,
        Joined::Other => true,
    };
    if state.separators > 0 && separate {
        output.push(' ');
    }
    state.separators = 0;
    state.joined = if word { Joined::Word } else { Joined::Other };
    output.push(value);
}

#[derive(Debug)]
struct Edge {
    to: usize,
    text: String,
    start: usize,
    end: usize,
    selection: Option<Rc<Selection>>,
}

#[derive(Debug, Default)]
struct GraphNode {
    previous: Option<char>,
    edges: Vec<Edge>,
}

#[derive(Debug)]
pub struct ViewGraph {
    layers: Vec<Vec<GraphNode>>,
    bytes: usize,
}

impl ViewGraph {
    pub const fn bytes(&self) -> usize {
        self.bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ViewKey {
    state: ViewState,
    previous: Option<char>,
}

fn previous_class(value: char) -> char {
    match value {
        '\n' => '\n',
        value if is_ascii_word(value) => 'a',
        value if regex_syntax::is_word_character(value) => '가',
        _ => '!',
    }
}

#[derive(Default)]
struct LayerKeys {
    keys: Vec<ViewKey>,
    index_of: HashMap<ViewKey, usize>,
}

impl LayerKeys {
    fn index(&mut self, key: ViewKey) -> usize {
        *self.index_of.entry(key).or_insert_with(|| {
            self.keys.push(key);
            self.keys.len() - 1
        })
    }
}

fn part_edges(part: &SourcePart, view: View, key: ViewKey, next: &mut LayerKeys) -> Vec<Edge> {
    let texts = part.view_texts(view);
    part.values
        .iter()
        .zip(texts)
        .enumerate()
        .map(|(reading, (value, text))| {
            let (text, state) = graph_view_text(text, view, key.state);
            let previous = text
                .chars()
                .next_back()
                .map_or(key.previous, |last| Some(previous_class(last)));
            let to = next.index(ViewKey { state, previous });
            let selection = (reading >= part.first_selected).then(|| {
                Rc::new(Selection {
                    start: part.start,
                    end: part.end,
                    value: Rc::clone(value),
                })
            });
            Edge {
                to,
                text,
                start: part.start,
                end: part.end,
                selection,
            }
        })
        .collect()
}

pub fn build_view_graph(parts: &[SourcePart], view: View) -> ViewGraph {
    let mut layers = vec![vec![GraphNode::default()]];
    let mut current = vec![ViewKey {
        state: ViewState::default(),
        previous: None,
    }];
    for part in parts {
        let mut next = LayerKeys::default();
        let layer = layers.last_mut().map_or(&mut [][..], Vec::as_mut_slice);
        for (node, key) in layer.iter_mut().zip(&current) {
            node.edges = part_edges(part, view, *key, &mut next);
        }
        layers.push(
            next.keys
                .iter()
                .map(|key| GraphNode {
                    previous: key.previous,
                    edges: Vec::new(),
                })
                .collect(),
        );
        current = next.keys;
    }
    let bytes = layers
        .iter()
        .flatten()
        .flat_map(|node| &node.edges)
        .map(|edge| edge.text.len())
        .sum();
    ViewGraph { layers, bytes }
}

#[derive(Clone, Debug)]
pub struct Thread {
    pc: u32,
    pub start: usize,
    end: usize,
    pub path: Path,
}

#[derive(Debug, Default)]
struct ThreadSet {
    threads: Vec<Thread>,
    indices: Vec<u32>,
}

impl ThreadSet {
    fn reset(&mut self, size: usize) {
        if self.indices.is_empty() {
            self.indices = vec![0; size];
        }
        for thread in &self.threads {
            self.indices[thread.pc as usize] = 0;
        }
        self.threads.clear();
    }

    fn add(&mut self, thread: Thread) {
        if self.indices[thread.pc as usize] != 0 {
            return;
        }
        self.threads.push(thread);
        self.indices[self.threads.last().map_or(0, |thread| thread.pc as usize)] =
            u32::try_from(self.threads.len()).unwrap_or(u32::MAX);
    }
}

#[derive(Debug, Default)]
struct NodeRun {
    set: ThreadSet,
    prefix: Path,
    reached: bool,
}

pub type Emit<'e> = &'e mut dyn FnMut(&Thread) -> bool;

struct Step<'p> {
    prefix: &'p Path,
    previous: Option<char>,
    value: Option<char>,
    start: usize,
    end: usize,
    start_thread: bool,
}

struct Stepper<'g, 'e> {
    program: &'g DecodeProgram,
    visited: Vec<u32>,
    generation: u32,
    stack: Vec<Thread>,
    done: bool,
    emit: Emit<'e>,
}

impl Stepper<'_, '_> {
    fn step(&mut self, current: &[Thread], next: &mut ThreadSet, step: &Step<'_>) {
        next.reset(self.program.len());
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.visited.fill(0);
            self.generation = 1;
        }
        for thread in current {
            self.closure(thread.clone(), next, step);
        }
        if step.start_thread && self.program.start_may_accept(step.value) {
            let thread = Thread {
                pc: self.program.start(),
                start: step.start,
                end: step.start,
                path: step.prefix.clone(),
            };
            self.closure(thread, next, step);
        }
    }

    fn closure(&mut self, initial: Thread, next: &mut ThreadSet, step: &Step<'_>) {
        self.stack.clear();
        self.stack.push(initial);
        while !self.done {
            let Some(thread) = self.stack.pop() else {
                return;
            };
            let visited = &mut self.visited[thread.pc as usize];
            if *visited != self.generation {
                *visited = self.generation;
                self.execute(thread, next, step);
            }
        }
    }

    fn execute(&mut self, mut thread: Thread, next: &mut ThreadSet, step: &Step<'_>) {
        match self.program.inst(thread.pc) {
            Inst::Split(out, arg) => {
                let alternate = Thread {
                    pc: *arg,
                    ..thread.clone()
                };
                thread.pc = *out;
                self.stack.extend([alternate, thread]);
            }
            Inst::Assert(assertion, out) if assertion.holds(step.previous, step.value) => {
                thread.pc = *out;
                self.stack.push(thread);
            }
            Inst::Match => self.done = (self.emit)(&thread),
            Inst::Char(ranges, out)
                if step
                    .value
                    .is_some_and(|value| ranges_contain(ranges, value)) =>
            {
                thread.pc = *out;
                thread.end = step.end;
                next.add(thread);
            }
            Inst::Fail | Inst::Assert(..) | Inst::Char(..) => {}
        }
    }
}

struct Matcher<'g, 'e> {
    stepper: Stepper<'g, 'e>,
    current: Vec<NodeRun>,
    next: Vec<NodeRun>,
    left: ThreadSet,
    right: ThreadSet,
}

fn resize_runs(runs: &mut Vec<NodeRun>, count: usize, size: usize) {
    runs.resize_with(count, NodeRun::default);
    for run in runs.iter_mut() {
        run.set.reset(size);
        run.prefix = None;
        run.reached = false;
    }
}

pub fn match_view_graph(graph: &ViewGraph, program: &DecodeProgram, emit: Emit<'_>) {
    let size = program.len();
    let mut matcher = Matcher {
        stepper: Stepper {
            program,
            visited: vec![0; size],
            generation: 0,
            stack: Vec::new(),
            done: false,
            emit,
        },
        current: Vec::new(),
        next: Vec::new(),
        left: ThreadSet::default(),
        right: ThreadSet::default(),
    };
    resize_runs(&mut matcher.current, graph.layers[0].len(), size);
    matcher.current[0].reached = true;
    matcher.left.reset(size);
    matcher.right.reset(size);
    let last = graph.layers.len() - 1;
    for (index, layer) in graph.layers.iter().enumerate() {
        if matcher.stepper.done {
            return;
        }
        if index == last {
            matcher.finish(layer);
            return;
        }
        resize_runs(&mut matcher.next, graph.layers[index + 1].len(), size);
        matcher.advance_layer(layer);
        std::mem::swap(&mut matcher.current, &mut matcher.next);
    }
}

impl Matcher<'_, '_> {
    fn finish(&mut self, layer: &[GraphNode]) {
        for (node, run) in layer.iter().zip(&self.current) {
            if run.reached {
                let step = Step {
                    prefix: &run.prefix,
                    previous: node.previous,
                    value: None,
                    start: 0,
                    end: 0,
                    start_thread: true,
                };
                self.stepper.step(&run.set.threads, &mut self.right, &step);
            }
        }
    }

    fn advance_layer(&mut self, layer: &[GraphNode]) {
        let reached: Vec<bool> = self.current.iter().map(|run| run.reached).collect();
        let edges = layer
            .iter()
            .enumerate()
            .filter(|(index, _)| reached[*index])
            .flat_map(|(index, node)| {
                node.edges
                    .iter()
                    .map(move |edge| (index, node.previous, edge))
            });
        for (index, previous, edge) in edges {
            self.advance(index, previous, edge);
            if self.stepper.done {
                return;
            }
        }
    }

    fn enter_edge(&mut self, run: usize, edge: &Edge) -> Path {
        self.left.reset(self.stepper.program.len());
        let mut paths: HashMap<usize, Path> = HashMap::new();
        let mut select = |path: &Path| -> Path {
            let Some(selection) = edge.selection.as_ref() else {
                return path.clone();
            };
            paths
                .entry(path_key(path))
                .or_insert_with(|| {
                    Some(Rc::new(PathNode {
                        previous: path.clone(),
                        selection: Rc::clone(selection),
                    }))
                })
                .clone()
        };
        let prefix = select(&self.current[run].prefix);
        for thread in &self.current[run].set.threads {
            self.left.add(Thread {
                path: select(&thread.path),
                ..thread.clone()
            });
        }
        prefix
    }

    fn advance(&mut self, run: usize, mut previous: Option<char>, edge: &Edge) {
        let prefix = self.enter_edge(run, edge);
        let start_from = match (&prefix, self.stepper.program.max_chars()) {
            (None, Some(max)) => edge.text.chars().count().checked_sub(max),
            _ => Some(0),
        };
        for (index, value) in edge.text.chars().enumerate() {
            let start_thread = start_from.is_none_or(|from| index >= from);
            let idle = self.left.threads.is_empty()
                && (!start_thread || !self.stepper.program.start_may_accept(Some(value)));
            if !idle {
                let step = Step {
                    prefix: &prefix,
                    previous,
                    value: Some(value),
                    start: edge.start,
                    end: edge.end,
                    start_thread,
                };
                self.stepper
                    .step(&self.left.threads, &mut self.right, &step);
                std::mem::swap(&mut self.left, &mut self.right);
            }
            previous = Some(value);
            if self.stepper.done {
                return;
            }
        }
        let target = &mut self.next[edge.to];
        if !target.reached {
            target.reached = true;
            target.prefix = prefix;
        }
        for thread in &self.left.threads {
            target.set.add(thread.clone());
        }
    }
}

pub fn materialize_path(
    input: &str,
    path: &Path,
    confirmed: &Path,
    start: usize,
) -> (String, Path) {
    let mut selections: Vec<&Rc<Selection>> = Vec::new();
    let mut current = path.as_ref();
    while let Some(node) = current {
        selections.push(&node.selection);
        current = node.previous.as_ref();
    }
    let mut current = confirmed.as_ref();
    while let Some(node) = current {
        if node.selection.end <= start {
            selections.push(&node.selection);
        }
        current = node.previous.as_ref();
    }
    selections.sort_by_key(|selection| selection.start);
    let mut output = String::with_capacity(input.len());
    let mut position = 0;
    let mut combined: Path = None;
    for selection in selections {
        if selection.start < position {
            continue;
        }
        output.push_str(&input[position..selection.start]);
        output.push_str(&selection.value);
        position = selection.end;
        combined = Some(Rc::new(PathNode {
            previous: combined,
            selection: Rc::clone(selection),
        }));
    }
    output.push_str(&input[position..]);
    (output, combined)
}
