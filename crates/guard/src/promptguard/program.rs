use regex_syntax::hir::{Class, Hir, HirKind, Look, Repetition};
use regex_syntax::is_word_character;

use super::pattern::{Pattern, max_match_chars};

use chatbot_platform::errorchain::Chain;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assertion {
    BeginText,
    EndText,
    BeginLine,
    EndLine,
    AsciiWordBoundary,
    NotAsciiWordBoundary,
    WordBoundary,
    NotWordBoundary,
}

impl Assertion {
    fn from_look(look: Look) -> Result<Self, String> {
        match look {
            Look::Start => Ok(Self::BeginText),
            Look::End => Ok(Self::EndText),
            Look::StartLF => Ok(Self::BeginLine),
            Look::EndLF => Ok(Self::EndLine),
            Look::WordAscii => Ok(Self::AsciiWordBoundary),
            Look::WordAsciiNegate => Ok(Self::NotAsciiWordBoundary),
            Look::WordUnicode => Ok(Self::WordBoundary),
            Look::WordUnicodeNegate => Ok(Self::NotWordBoundary),
            other => Err(format!("unsupported decode assertion {other:?}")),
        }
    }

    pub fn holds(self, previous: Option<char>, value: Option<char>) -> bool {
        match self {
            Self::BeginText => previous.is_none(),
            Self::EndText => value.is_none(),
            Self::BeginLine => previous.is_none_or(|previous| previous == '\n'),
            Self::EndLine => value.is_none_or(|value| value == '\n'),
            Self::AsciiWordBoundary => {
                previous.is_some_and(is_ascii_word) != value.is_some_and(is_ascii_word)
            }
            Self::NotAsciiWordBoundary => {
                previous.is_some_and(is_ascii_word) == value.is_some_and(is_ascii_word)
            }
            Self::WordBoundary => {
                previous.is_some_and(is_word_character) != value.is_some_and(is_word_character)
            }
            Self::NotWordBoundary => {
                previous.is_some_and(is_word_character) == value.is_some_and(is_word_character)
            }
        }
    }
}

pub const fn is_ascii_word(value: char) -> bool {
    value.is_ascii_alphanumeric() || value == '_'
}

pub type Ranges = Box<[(char, char)]>;

#[derive(Clone, Debug)]
pub enum Inst {
    Fail,
    Split(u32, u32),
    Assert(Assertion, u32),
    Char(Ranges, u32),
    Match,
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Fail,
    Char(Ranges),
    Assert(Assertion),
    Capture(Box<Self>),
    Concat(Vec<Self>),
    Alternate(Vec<Self>),
    Star(Box<Self>, bool),
    Plus(Box<Self>, bool),
    Quest(Box<Self>, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatOp {
    Star,
    Plus,
    Quest,
}

impl Node {
    fn nullable(&self) -> bool {
        match self {
            Self::Empty | Self::Assert(_) | Self::Star(..) | Self::Quest(..) => true,
            Self::Fail | Self::Char(_) => false,
            Self::Capture(sub) | Self::Plus(sub, _) => sub.nullable(),
            Self::Concat(subs) => subs.iter().all(Self::nullable),
            Self::Alternate(subs) => subs.iter().any(Self::nullable),
        }
    }

    const fn repeat_op(&self) -> Option<(RepeatOp, bool)> {
        match self {
            Self::Star(_, greedy) => Some((RepeatOp::Star, *greedy)),
            Self::Plus(_, greedy) => Some((RepeatOp::Plus, *greedy)),
            Self::Quest(_, greedy) => Some((RepeatOp::Quest, *greedy)),
            _ => None,
        }
    }

    fn simplify1(op: RepeatOp, sub: Self, greedy: bool) -> Self {
        if matches!(sub, Self::Empty) || sub.repeat_op() == Some((op, greedy)) {
            return sub;
        }
        let sub = Box::new(sub);
        match op {
            RepeatOp::Star => Self::Star(sub, greedy),
            RepeatOp::Plus => Self::Plus(sub, greedy),
            RepeatOp::Quest => Self::Quest(sub, greedy),
        }
    }

    fn from_hir(hir: &Hir) -> Result<Self, String> {
        match hir.kind() {
            HirKind::Empty => Ok(Self::Empty),
            HirKind::Literal(literal) => Self::literal(&literal.0),
            HirKind::Class(Class::Unicode(class)) => Ok(Self::class(
                class
                    .ranges()
                    .iter()
                    .map(|range| (range.start(), range.end()))
                    .collect(),
            )),
            HirKind::Class(Class::Bytes(_)) => {
                Err("byte classes have no decode meaning".to_owned())
            }
            HirKind::Look(look) => Assertion::from_look(*look).map(Self::Assert),
            HirKind::Repetition(repetition) => Self::repetition(repetition),
            HirKind::Capture(capture) => Ok(Self::Capture(Box::new(Self::from_hir(&capture.sub)?))),
            HirKind::Concat(subs) => subs
                .iter()
                .map(Self::from_hir)
                .collect::<Result<_, _>>()
                .map(Self::Concat),
            HirKind::Alternation(subs) => subs
                .iter()
                .map(Self::from_hir)
                .collect::<Result<_, _>>()
                .map(Self::Alternate),
        }
    }

    fn literal(bytes: &[u8]) -> Result<Self, String> {
        let text =
            std::str::from_utf8(bytes).map_err(|_| "decode literal is not UTF-8".to_owned())?;
        Ok(Self::Concat(
            text.chars()
                .map(|value| Self::Char(Box::new([(value, value)])))
                .collect(),
        ))
    }

    fn class(ranges: Ranges) -> Self {
        if ranges.is_empty() {
            Self::Fail
        } else {
            Self::Char(ranges)
        }
    }

    fn repetition(repetition: &Repetition) -> Result<Self, String> {
        let sub = Self::from_hir(&repetition.sub)?;
        let greedy = repetition.greedy;
        let min = usize::try_from(repetition.min).map_err(|error| Chain(&error).to_string())?;
        Ok(match repetition.max {
            Some(0) if min == 0 => Self::Empty,
            None if min == 0 => Self::simplify1(RepeatOp::Star, sub, greedy),
            None => {
                let mut subs = vec![sub.clone(); min - 1];
                subs.push(Self::simplify1(RepeatOp::Plus, sub, greedy));
                Self::Concat(subs)
            }
            Some(1) if min == 1 => sub,
            Some(max) => Self::bounded(
                &sub,
                min,
                usize::try_from(max).map_err(|error| Chain(&error).to_string())?,
                greedy,
            ),
        })
    }

    fn bounded(sub: &Self, min: usize, max: usize, greedy: bool) -> Self {
        let mut prefix = vec![sub.clone(); min];
        if max > min {
            let mut suffix = Self::simplify1(RepeatOp::Quest, sub.clone(), greedy);
            for _ in min + 1..max {
                suffix = Self::simplify1(
                    RepeatOp::Quest,
                    Self::Concat(vec![sub.clone(), suffix]),
                    greedy,
                );
            }
            if prefix.is_empty() {
                return suffix;
            }
            prefix.push(suffix);
        }
        if prefix.is_empty() {
            Self::Fail
        } else {
            Self::Concat(prefix)
        }
    }
}

struct Compiler {
    insts: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> u32 {
        self.insts.push(inst);
        u32::try_from(self.insts.len() - 1).unwrap_or(u32::MAX)
    }

    const fn split(greedy: bool, body: u32, next: u32) -> Inst {
        if greedy {
            Inst::Split(body, next)
        } else {
            Inst::Split(next, body)
        }
    }

    fn compile(&mut self, node: &Node, next: u32) -> u32 {
        match node {
            Node::Empty => next,
            Node::Fail => 0,
            Node::Char(ranges) => self.emit(Inst::Char(ranges.clone(), next)),
            Node::Assert(assertion) => self.emit(Inst::Assert(*assertion, next)),
            Node::Capture(sub) => self.compile(sub, next),
            Node::Concat(subs) => subs
                .iter()
                .rev()
                .fold(next, |next, sub| self.compile(sub, next)),
            Node::Alternate(subs) => self.alternate(subs, next),
            Node::Quest(sub, greedy) => {
                let body = self.compile(sub, next);
                self.emit(Self::split(*greedy, body, next))
            }
            Node::Plus(sub, greedy) => self.plus(sub, *greedy, next),
            Node::Star(sub, greedy) if sub.nullable() => {
                let body = self.plus(sub, *greedy, next);
                self.emit(Self::split(*greedy, body, next))
            }
            Node::Star(sub, greedy) => {
                let start = self.emit(Inst::Fail);
                let body = self.compile(sub, start);
                self.insts[start as usize] = Self::split(*greedy, body, next);
                start
            }
        }
    }

    fn plus(&mut self, sub: &Node, greedy: bool, next: u32) -> u32 {
        let repeat = self.emit(Inst::Fail);
        let body = self.compile(sub, repeat);
        self.insts[repeat as usize] = Self::split(greedy, body, next);
        body
    }

    fn alternate(&mut self, subs: &[Node], next: u32) -> u32 {
        let starts: Vec<u32> = subs.iter().map(|sub| self.compile(sub, next)).collect();
        let Some((&last, rest)) = starts.split_last() else {
            return 0;
        };
        rest.iter()
            .rev()
            .fold(last, |tail, &head| self.emit(Inst::Split(head, tail)))
    }
}

#[derive(Debug)]
pub struct DecodeProgram {
    insts: Box<[Inst]>,
    start: u32,
    first: Box<[u32]>,
    first_ascii: u128,
    match_empty: bool,
    max_chars: Option<usize>,
}

impl DecodeProgram {
    pub fn new(regex: &Pattern) -> Result<Self, String> {
        let node = Node::from_hir(regex.hir())?;
        let mut compiler = Compiler {
            insts: vec![Inst::Fail, Inst::Match],
        };
        let start = compiler.compile(&node, 1);
        let mut program = Self {
            insts: compiler.insts.into_boxed_slice(),
            start,
            first: Box::default(),
            first_ascii: 0,
            match_empty: false,
            max_chars: max_match_chars(regex.hir()),
        };
        program.collect_first();
        Ok(program)
    }

    fn collect_first(&mut self) {
        let mut visited = vec![false; self.insts.len()];
        let mut stack = vec![self.start];
        let mut first = Vec::new();
        while let Some(pc) = stack.pop() {
            if std::mem::replace(&mut visited[pc as usize], true) {
                continue;
            }
            match &self.insts[pc as usize] {
                Inst::Split(out, arg) => stack.extend([*out, *arg]),
                Inst::Assert(_, out) => stack.push(*out),
                Inst::Match => self.match_empty = true,
                Inst::Char(..) => first.push(pc),
                Inst::Fail => {}
            }
        }
        self.first_ascii = (0..128_u8)
            .filter(|byte| {
                first
                    .iter()
                    .any(|&pc| self.char_matches(pc, char::from(*byte)))
            })
            .fold(0, |bits, byte| bits | (1 << byte));
        self.first = first.into_boxed_slice();
    }

    pub fn inst(&self, pc: u32) -> &Inst {
        &self.insts[pc as usize]
    }

    pub const fn len(&self) -> usize {
        self.insts.len()
    }

    pub const fn start(&self) -> u32 {
        self.start
    }

    pub const fn max_chars(&self) -> Option<usize> {
        self.max_chars
    }

    fn char_matches(&self, pc: u32, value: char) -> bool {
        matches!(self.inst(pc), Inst::Char(ranges, _) if ranges_contain(ranges, value))
    }

    pub fn start_may_accept(&self, value: Option<char>) -> bool {
        if self.match_empty {
            return true;
        }
        let Some(value) = value else {
            return false;
        };
        if value.is_ascii() {
            return self.first_ascii & (1 << u32::from(value)) != 0;
        }
        self.first.iter().any(|&pc| self.char_matches(pc, value))
    }
}

pub fn ranges_contain(ranges: &[(char, char)], value: char) -> bool {
    let index = ranges.partition_point(|&(_, end)| end < value);
    ranges.get(index).is_some_and(|&(start, _)| start <= value)
}
